//! ACP `session/update` notifications and JSON-RPC responses as Activity.
//!
//! Assistant and reasoning chunks accumulate into one bounded keyed row until a tool call or
//! the prompt's terminal response closes the message. `tool_call` / `tool_call_update` pair by
//! `toolCallId`, with completed states monotonic and their retained state released. ACP
//! `session/load` history replay is excluded using the negotiated capability and the prompt
//! terminal boundary; that phase survives checkpoint restore. JSON-RPC errors become `error`
//! items only for an open turn, and the `session/prompt` response's `stopReason` supplies the
//! final-turn outcome; missing or unrecognized terminal evidence never manufactures success.

use std::collections::HashMap;

use serde_json::{Map, Value};

use protocol as p;

use crate::activity::time::field_ms;
use crate::activity::{
    error_event, lifecycle_event, record_unknown, string_field, ActivityEvent, RecentKeys,
    RunEndOutcome, RunFacts,
};

mod stream;
mod tools;

use stream::StreamAccum;
use tools::ToolState;

#[derive(Default)]
pub struct AcpParser {
    session_started: bool,
    load_session: bool,
    awaiting_load: bool,
    message_seq: u64,
    current_message: Option<StreamAccum>,
    thought_seq: u64,
    current_thought: Option<StreamAccum>,
    tools: HashMap<String, ToolState>,
    /// Recently completed tool ids; active tools remain pinned in `tools`.
    completed_tools: RecentKeys,
    unknown: HashMap<String, u64>,
    turn_open: bool,
}

impl AcpParser {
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
        let before = out.len();
        let timestamp = field_ms(obj, "timestampMs").or_else(|| field_ms(obj, "timestamp"));
        match (string_field(obj, "method"), obj.get("id")) {
            (Some(_), Some(_)) => {}
            (Some(method), None) => self.notification(method, obj, facts, timestamp, out),
            (None, Some(id)) if !id.is_null() => self.response(obj, facts, out),
            _ => {}
        }
        for event in &mut out[before..] {
            if event.timestamp_ms.is_none() {
                event.timestamp_ms = timestamp;
            }
        }
    }

    fn notification(
        &mut self,
        method: &str,
        obj: &Map<String, Value>,
        facts: &mut RunFacts,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        if method != "session/update" {
            if is_ignored_metadata_method(method) {
                return;
            }
            self.unknown_type(method, None, out);
            return;
        }
        if self.awaiting_load {
            // ACP `session/load` replays complete session history through `session/update`
            // before its response; that history is not this Round's Activity.
            return;
        }
        let Some((kind, update)) =
            super::session_update(obj.get("params"), facts.session_id.as_deref())
        else {
            return;
        };
        match kind {
            "agent_message_chunk" | "agent_thought_chunk" => {
                let Some(text) = update.get("content").and_then(block_text) else {
                    return;
                };
                self.open_turn(facts);
                if kind == "agent_message_chunk" {
                    self.close_thought(out);
                    self.append_message(text, kind, out);
                } else {
                    self.close_message(out);
                    self.append_thought(text, kind, out);
                }
            }
            "tool_call" | "tool_call_update" => {
                self.open_turn(facts);
                if kind == "tool_call" {
                    self.close_message(out);
                    self.close_thought(out);
                }
                self.tool_call(update, kind, timestamp, out);
            }
            "plan"
            | "available_commands_update"
            | "current_mode_update"
            | "user_message_chunk"
            | "session_info_update"
            | "usage_update" => {}
            other if is_ignored_metadata_method(other) => {}
            other => self.unknown_type("session/update", Some(other), out),
        }
    }

    fn response(
        &mut self,
        obj: &Map<String, Value>,
        facts: &mut RunFacts,
        out: &mut Vec<ActivityEvent>,
    ) {
        if let Some(error) = obj.get("error") {
            if self.awaiting_load {
                // `session/load` rejection is protocol control; keep the replay gate for the
                // next attempt and never turn it into Activity or a turn outcome.
                return;
            }
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("ACP error")
                .to_owned();
            let mut event = error_event(message);
            event.source_type = Some("error".to_owned());
            out.push(event);
            if self.turn_open {
                self.finish_turn(RunEndOutcome::Failed, facts, out);
            }
            if self.load_session && facts.session_id.is_some() {
                self.awaiting_load = true;
            }
            return;
        }
        let Some(result) = obj.get("result").and_then(Value::as_object) else {
            return;
        };
        if let Some(model) = result
            .get("models")
            .and_then(Value::as_object)
            .and_then(|models| string_field(models, "currentModelId"))
        {
            facts.model = Some(model.to_owned());
        }
        if result.contains_key("protocolVersion") {
            self.load_session = result
                .get("agentCapabilities")
                .and_then(Value::as_object)
                .and_then(|capabilities| capabilities.get("loadSession"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            return;
        }
        if self.awaiting_load {
            // Any successful response while awaiting load is its response, even when it is
            // an empty `{}`; replay ends and the next updates belong to the new prompt.
            if let Some(session) = string_field(result, "sessionId") {
                self.ensure_session(session, facts, out);
            }
            self.awaiting_load = false;
            return;
        }
        if let Some(session) = string_field(result, "sessionId") {
            self.ensure_session(session, facts, out);
            return;
        }
        if let Some(stop) =
            string_field(result, "stopReason").filter(|stop| !stop.trim().is_empty())
        {
            self.terminal(stop, facts, out);
            return;
        }
        if self.turn_open {
            // A started turn received a terminal response without a valid stopReason.
            let mut event = error_event("ACP session/prompt response is missing stopReason");
            event.source_type = Some("error".to_owned());
            out.push(event);
            facts.end_outcome = None;
            self.turn_open = false;
            self.close_message(out);
            self.close_thought(out);
            if self.load_session {
                self.awaiting_load = true;
            }
        }
    }

    fn terminal(&mut self, stop: &str, facts: &mut RunFacts, out: &mut Vec<ActivityEvent>) {
        if let Some(outcome) = stop_outcome(stop) {
            facts.end_outcome = Some(outcome);
        } else {
            facts.end_outcome = None;
        }
        let mut event = lifecycle_event(p::LifecycleScope::Turn, p::LifecyclePhase::End);
        if let p::ActivityData::Lifecycle(data) = &mut event.data {
            data.stop_reason = Some(stop.to_owned());
            if stop == "cancelled" {
                data.aborted = Some(true);
            }
        }
        event.source_type = Some("session/prompt".to_owned());
        out.push(event);
        self.turn_open = false;
        self.close_message(out);
        self.close_thought(out);
        if self.load_session && facts.session_id.is_some() {
            self.awaiting_load = true;
        }
    }

    fn ensure_session(
        &mut self,
        session: &str,
        facts: &mut RunFacts,
        out: &mut Vec<ActivityEvent>,
    ) {
        facts.session_id.get_or_insert_with(|| session.to_owned());
        if !self.session_started {
            self.session_started = true;
            let mut event = lifecycle_event(p::LifecycleScope::Session, p::LifecyclePhase::Start);
            event.source_type = Some("session".to_owned());
            out.push(event);
        }
    }

    fn open_turn(&mut self, facts: &mut RunFacts) {
        if !self.turn_open {
            self.turn_open = true;
            facts.end_outcome = None;
        }
    }

    fn finish_turn(
        &mut self,
        outcome: RunEndOutcome,
        facts: &mut RunFacts,
        out: &mut Vec<ActivityEvent>,
    ) {
        let mut event = lifecycle_event(p::LifecycleScope::Turn, p::LifecyclePhase::End);
        if let p::ActivityData::Lifecycle(data) = &mut event.data {
            data.stop_reason = Some(outcome_token(outcome).to_owned());
            if outcome == RunEndOutcome::Interrupted {
                data.aborted = Some(true);
            }
        }
        event.source_type = Some("session/prompt".to_owned());
        out.push(event);
        facts.end_outcome = Some(outcome);
        self.turn_open = false;
        self.close_message(out);
        self.close_thought(out);
    }

    fn unknown_type(&mut self, kind: &str, subtype: Option<&str>, out: &mut Vec<ActivityEvent>) {
        let key = format!("acp-unk:{kind}:{}", subtype.unwrap_or("-"));
        out.push(record_unknown(&mut self.unknown, key, kind, subtype));
    }

    /// An unfinished turn at handling end has no conclusive terminal outcome.
    pub(crate) fn finish(&mut self, facts: &mut RunFacts) {
        if self.turn_open {
            facts.end_outcome = None;
        }
    }
}

fn is_ignored_metadata_method(method: &str) -> bool {
    matches!(
        method,
        "_auth/status_update" | "auth/status_update" | "quota/status_update"
    )
}

fn stop_outcome(stop: &str) -> Option<RunEndOutcome> {
    match stop {
        "end_turn" | "max_tokens" | "max_turn_requests" => Some(RunEndOutcome::Completed),
        "cancelled" => Some(RunEndOutcome::Interrupted),
        "refusal" => Some(RunEndOutcome::Failed),
        _ => None,
    }
}

fn outcome_token(outcome: RunEndOutcome) -> &'static str {
    match outcome {
        RunEndOutcome::Completed => "completed",
        RunEndOutcome::Failed => "failed",
        RunEndOutcome::Interrupted => "interrupted",
    }
}

fn block_text(block: &Value) -> Option<&str> {
    let block = block.as_object()?;
    if string_field(block, "type") != Some("text") {
        return None;
    }
    string_field(block, "text").filter(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use super::tools::safe_input;
    use super::*;
    use serde_json::json;

    #[test]
    fn chunks_require_a_matching_session_and_nonempty_text() {
        let mut parser = AcpParser::new();
        let mut facts = RunFacts::default();
        let mut out = Vec::new();
        let chunk = |id: &str, text: &str| {
            json!({"method":"session/update","params":{
                "sessionId":id,"update":{"sessionUpdate":"agent_thought_chunk",
                    "content":{"type":"text","text":text}}
            }})
        };
        parser.push(&chunk("s", "early"), &mut facts, &mut out);
        facts.session_id = Some("s".into());
        parser.push(&chunk("other", "foreign"), &mut facts, &mut out);
        parser.push(&chunk("s", ""), &mut facts, &mut out);
        assert!(!parser.turn_open);
        assert!(out.is_empty());
        parser.push(&chunk("s", "thinking"), &mut facts, &mut out);
        assert!(parser.turn_open);
    }

    #[test]
    fn completed_tool_retains_only_its_terminal_id() {
        let mut parser = AcpParser::new();
        let mut facts = RunFacts::default();
        let mut out = Vec::new();
        for record in [
            json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}),
            json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1"}}),
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Bash",
                    "status":"in_progress","rawInput":{"command":"one"}}}}),
        ] {
            parser.push(&record, &mut facts, &mut out);
        }
        assert_eq!(parser.tools.len(), 1);
        parser.push(
            &json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"tool_call_update","toolCallId":"t1",
                    "status":"completed","rawOutput":"done"}}}),
            &mut facts,
            &mut out,
        );
        assert!(parser.tools.is_empty(), "terminal tool state is released");
        assert!(parser.completed_tools.contains("t1"));
        let late = {
            let mut out = Vec::new();
            parser.push(
                &json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                    "update":{"sessionUpdate":"tool_call_update","toolCallId":"t1",
                        "status":"in_progress"}}}),
                &mut facts,
                &mut out,
            );
            out
        };
        assert!(late.is_empty(), "a completed tool never reopens");
    }

    #[test]
    fn safe_input_keeps_only_allowed_scalar_fields() {
        let projected = safe_input(
            Some("execute"),
            &json!({"command":"ls","args":["-la"],"content":"SECRET","env":{"TOKEN":"x"}}),
        )
        .unwrap();
        assert_eq!(projected, json!({"command":"ls","args":["-la"]}));
        assert_eq!(safe_input(Some("edit"), &json!("SECRET patch")), None);
    }
}
