//! Agent Client Protocol (ACP): stdio newline-delimited JSON-RPC 2.0.
//!
//! The Worker is the ACP client. It opens one fresh Session in the Task directory
//! (`session/new`), prompts it (`session/prompt`), and follows `session/update`
//! notifications. When the agent advertises `agentCapabilities.loadSession`, a later Round
//! reuses the saved Session id through `session/load` before its `session/prompt`; otherwise
//! the still-live Session receives `session/prompt` directly. `session/cancel` is the native
//! pause notification, and the `session/prompt` response is the turn's terminal record.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::TextAccum;
use crate::activity::u64_field;
use crate::harness::codec::{
    line, round_note, rpc, rpc_error, rpc_request, rpc_result, text, Decoded, Rpc,
};
use crate::harness::state::{Command, Native, NativeReply, Op};

/// The only `session/update` kinds that prove actual agent execution. Metadata updates
/// (`available_commands_update`, `current_mode_update`, `plan`, ...) never open a Round.
const EXECUTION_UPDATES: [&str; 4] = [
    "agent_message_chunk",
    "agent_thought_chunk",
    "tool_call",
    "tool_call_update",
];

#[derive(Debug)]
pub struct Codec {
    next_id: i64,
    session_id: Option<String>,
    cwd: Option<PathBuf>,
    /// `initialize` advertised `agentCapabilities.loadSession`.
    can_load: bool,
    /// Request ids owned by an [`Op`], or by a pending `session/load` before its prompt.
    pending: HashMap<i64, Pending>,
    /// The next prompt reuses the saved session through `session/load` when supported.
    needs_load: bool,
    /// A `session/prompt` request is outstanding; updates outside one are protocol history.
    prompt_in_flight: bool,
    /// At least one execution `session/update` proved work for the active prompt.
    turn_activity: bool,
    /// Monotonic order of the last observed assistant text chunk in the active turn.
    next_text_order: u64,
    /// Current attributed assistant message for the active turn's Round Result.
    attributed_message: Option<AttributedMessage>,
    /// Unattributed assistant chunks (for example a leading warning without `messageId`).
    unattributed_message: TextAccum,
    /// Order of the last chunk appended to `unattributed_message`.
    unattributed_order: u64,
    /// Last complete attributed assistant message observed in the active turn.
    last_attributed: Option<OrderedText>,
    /// Last complete unattributed assistant block observed in the active turn.
    last_unattributed: Option<OrderedText>,
}

#[derive(Debug)]
struct AttributedMessage {
    id: String,
    text: TextAccum,
    last_order: u64,
}

#[derive(Debug, Clone)]
struct OrderedText {
    order: u64,
    text: String,
}

impl Default for Codec {
    fn default() -> Self {
        Self {
            next_id: 0,
            session_id: None,
            cwd: None,
            can_load: false,
            pending: HashMap::new(),
            needs_load: false,
            prompt_in_flight: false,
            turn_activity: false,
            next_text_order: 0,
            attributed_message: None,
            unattributed_message: TextAccum::new(protocol::MAX_OUTPUT_TEXT_BYTES),
            unattributed_order: 0,
            last_attributed: None,
            last_unattributed: None,
        }
    }
}

#[derive(Debug)]
enum Pending {
    Prompt(Op),
    Load { op: Op, message: String },
}

impl Codec {
    /// A JSON-RPC request not owned by an [`Op`] (the initialize/session-open handshake).
    pub fn request(&mut self, method: &str, params: Value) -> (i64, Vec<u8>) {
        rpc_request(&mut self.next_id, method, params)
    }

    pub fn initialize_params() -> Value {
        json!({
            "protocolVersion": 1,
            "clientCapabilities": {},
            "clientInfo": {"name": "myrlet", "version": env!("CARGO_PKG_VERSION")},
        })
    }

    /// Validate the `initialize` answer and record the advertised Session loading capability.
    pub fn negotiated(&mut self, result: &Value) -> Result<(), String> {
        let version = result.get("protocolVersion").and_then(Value::as_u64);
        if version != Some(1) {
            return Err(format!(
                "unsupported ACP protocolVersion {} (expected 1)",
                result
                    .get("protocolVersion")
                    .map_or_else(|| "missing".to_owned(), ToString::to_string)
            ));
        }
        self.can_load = result
            .get("agentCapabilities")
            .and_then(Value::as_object)
            .and_then(|capabilities| capabilities.get("loadSession"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        Ok(())
    }

    pub fn new_session_params(cwd: &Path) -> Value {
        json!({"cwd": cwd.display().to_string(), "mcpServers": []})
    }

    /// Bind the Session opened by `session/new`; `cwd` is reused by later `session/load`.
    pub fn opened(&mut self, result: &Value, cwd: &Path) -> Option<&str> {
        let id = text(result, "sessionId").filter(|id| !id.trim().is_empty())?;
        self.session_id = Some(id.to_owned());
        self.cwd = Some(cwd.to_path_buf());
        self.session_id.as_deref()
    }

    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    /// Only the startup prompt has a deterministic id: the request immediately
    /// following session/new or the requested session/set_model. Never resend it.
    pub fn resume_startup(&mut self, op: Op) {
        self.next_id += 1;
        self.pending.insert(self.next_id, Pending::Prompt(op));
        self.prompt_in_flight = true;
    }

    pub fn resume_requests(&mut self) {
        self.next_id = crate::harness::codec::recovered_id_base(self.next_id);
    }

    /// Decode one record from a replayed live Session whose previous request correlation was
    /// lost with the Worker process. A prompt response is still recognised by its `stopReason`
    /// (or error); notifications are applied to the active prompt state.
    pub fn replay_active_decoded(&mut self, record: &Value) -> Decoded {
        let mut decoded = Decoded::default();
        match rpc(record) {
            Rpc::Response { id, result } => {
                self.next_id = self.next_id.max(id);
                let is_prompt = result
                    .as_ref()
                    .ok()
                    .and_then(|value| text(value, "stopReason"))
                    .is_some()
                    || result.is_err();
                if is_prompt {
                    self.finish_recovered_prompt(result, &mut decoded);
                }
                decoded
            }
            Rpc::Notification {
                method: "session/update",
            } => {
                // Metadata or a different Session cannot reopen a settled prompt.
                self.prompt_in_flight = true;
                let update = self.decode(record);
                self.prompt_in_flight = self.turn_activity;
                update
            }
            _ => self.decode(record),
        }
    }

    fn finish_recovered_prompt(&mut self, result: Result<Value, String>, decoded: &mut Decoded) {
        // The old caller no longer exists. Preserve Round evidence, never its ACK.
        self.prompt_finished(0, result, decoded);
        decoded
            .events
            .retain(|event| !matches!(event, Native::Response { .. }));
        self.turn_activity = false;
    }

    /// Frame one command. `true` marks a staged `session/load` write whose success is not
    /// yet delivery of the prompt and must not acknowledge an idle Append.
    pub fn encode(&mut self, op: Op, command: &Command) -> Option<(Vec<u8>, bool)> {
        let session = self.session_id.clone()?;
        match command {
            Command::Prompt(message) => {
                self.reset_turn_text();
                self.turn_activity = false;
                if self.needs_load && self.can_load {
                    let cwd = self.cwd.clone()?;
                    let (id, bytes) = self.request(
                        "session/load",
                        json!({
                            "sessionId": session,
                            "cwd": cwd.display().to_string(),
                            "mcpServers": [],
                        }),
                    );
                    self.pending.insert(
                        id,
                        Pending::Load {
                            op,
                            message: message.clone(),
                        },
                    );
                    Some((bytes, true))
                } else {
                    Some((self.prompt_request(op, &session, message), false))
                }
            }
            // ACP has no separate Steer: a running Append is rejected before any write.
            Command::Steer(_) | Command::ClearQueue => None,
            Command::Interrupt => Some((
                line(&json!({
                    "jsonrpc": "2.0",
                    "method": "session/cancel",
                    "params": {"sessionId": session},
                })),
                false,
            )),
        }
    }

    fn prompt_request(&mut self, op: Op, session: &str, message: &str) -> Vec<u8> {
        let (id, bytes) = self.request(
            "session/prompt",
            json!({
                "sessionId": session,
                "prompt": [{"type": "text", "text": message}],
            }),
        );
        self.pending.insert(id, Pending::Prompt(op));
        self.prompt_in_flight = true;
        bytes
    }

    pub fn decode(&mut self, record: &Value) -> Decoded {
        let mut decoded = Decoded::default();
        match rpc(record) {
            Rpc::Request { method, id } => decoded.replies.push(decline(method, id)),
            Rpc::Notification { method } => {
                self.notification(method, record, &mut decoded);
            }
            Rpc::Response { id, result } => match self.pending.remove(&id) {
                Some(Pending::Load { op, message }) => match result {
                    Ok(_) => {
                        if let Some(session) = self.session_id.clone() {
                            let bytes = self.prompt_request(op, &session, &message);
                            decoded.followups.push((op, bytes));
                        }
                    }
                    Err(error) => {
                        decoded.events.push(Native::Response {
                            op,
                            result: Err(error),
                        });
                    }
                },
                Some(Pending::Prompt(op)) => {
                    self.prompt_finished(op, result, &mut decoded);
                }
                // Replay can end after session/update but before its terminal response.
                // A locally issued prompt always has a pending entry; never let an
                // uncorrelated late answer settle that newer prompt.
                None if self.prompt_in_flight
                    && self.pending.is_empty()
                    && result
                        .as_ref()
                        .map_or(true, |value| text(value, "stopReason").is_some()) =>
                {
                    self.finish_recovered_prompt(result, &mut decoded);
                }
                None => decoded.rpc.push((id, result)),
            },
            Rpc::Ignored => {}
        }
        decoded
    }

    fn notification(&mut self, method: &str, record: &Value, decoded: &mut Decoded) {
        if method != "session/update" || !self.prompt_in_flight {
            return;
        }
        let Some(params) = record.get("params").and_then(Value::as_object) else {
            return;
        };
        let Some(incoming) = params.get("sessionId").and_then(Value::as_str) else {
            return;
        };
        if self.session_id.as_deref() != Some(incoming) {
            return;
        }
        let Some(update) = params.get("update").and_then(Value::as_object) else {
            return;
        };
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !EXECUTION_UPDATES.contains(&kind) {
            return;
        }
        if matches!(kind, "tool_call" | "tool_call_update") {
            self.close_message_boundary();
        }
        if kind == "agent_message_chunk" {
            if let Some(chunk) = update
                .get("content")
                .and_then(|content| content.get("text"))
                .and_then(Value::as_str)
            {
                let message_id = update
                    .get("messageId")
                    .and_then(Value::as_str)
                    .filter(|id| !id.trim().is_empty());
                self.append_message(chunk, message_id);
            }
        }
        if !self.turn_activity {
            self.turn_activity = true;
            decoded.events.push(Native::TurnStarted);
        }
    }

    fn reset_turn_text(&mut self) {
        self.next_text_order = 0;
        self.attributed_message = None;
        self.unattributed_message.clear();
        self.unattributed_order = 0;
        self.last_attributed = None;
        self.last_unattributed = None;
    }

    fn append_message(&mut self, chunk: &str, message_id: Option<&str>) {
        self.next_text_order = self.next_text_order.saturating_add(1);
        let order = self.next_text_order;
        let Some(id) = message_id else {
            self.unattributed_order = order;
            self.unattributed_message.push(chunk);
            return;
        };
        let starts_new = self
            .attributed_message
            .as_ref()
            .is_none_or(|message| message.id != id);
        // Even a resumed message ID separates consecutive unattributed blocks.
        self.finish_unattributed();
        if starts_new {
            self.finish_attributed();
            self.attributed_message = Some(AttributedMessage {
                id: id.to_owned(),
                text: TextAccum::new(protocol::MAX_OUTPUT_TEXT_BYTES),
                last_order: order,
            });
        }
        if let Some(message) = &mut self.attributed_message {
            message.text.push(chunk);
            message.last_order = order;
        }
    }

    fn finish_attributed(&mut self) {
        if let Some(message) = self.attributed_message.take() {
            if let Some(text) = message.text.preview() {
                self.last_attributed = Some(OrderedText {
                    order: message.last_order,
                    text,
                });
            }
        }
    }

    fn finish_unattributed(&mut self) {
        if let Some(text) = self.unattributed_message.preview() {
            self.last_unattributed = Some(OrderedText {
                order: self.unattributed_order,
                text,
            });
        }
        self.unattributed_message.clear();
        self.unattributed_order = 0;
    }

    fn close_message_boundary(&mut self) {
        self.finish_attributed();
        self.finish_unattributed();
    }

    fn final_message_text(&self) -> Option<String> {
        let open_attributed = self.attributed_message.as_ref().and_then(|message| {
            message
                .text
                .preview()
                .map(|text| (message.last_order, text))
        });
        let open_unattributed = self
            .unattributed_message
            .preview()
            .map(|text| (self.unattributed_order, text));
        let completed = [
            self.last_attributed
                .as_ref()
                .map(|last| (last.order, last.text.clone())),
            self.last_unattributed
                .as_ref()
                .map(|last| (last.order, last.text.clone())),
        ];
        open_attributed
            .into_iter()
            .chain(open_unattributed)
            .chain(completed.into_iter().flatten())
            .max_by_key(|(order, _)| *order)
            .map(|(_, text)| text)
    }

    fn prompt_finished(&mut self, op: Op, result: Result<Value, String>, decoded: &mut Decoded) {
        self.prompt_in_flight = false;
        self.needs_load = self.can_load;
        let round_text = self.final_message_text();
        self.reset_turn_text();
        match result {
            Ok(value) => {
                let round_usage = acp_usage(&value);
                match text(&value, "stopReason").filter(|stop| !stop.trim().is_empty()) {
                    Some(stop) => {
                        let interrupted = stop == "cancelled";
                        decoded.events.push(Native::Response {
                            op,
                            result: Ok(NativeReply::default()),
                        });
                        push_round_note(round_text, round_usage, decoded);
                        decoded.events.push(Native::Settled { interrupted });
                    }
                    None => {
                        tracing::warn!("ACP session/prompt response is missing stopReason");
                        decoded.events.push(Native::Response {
                            op,
                            result: Err("ACP session/prompt response is missing stopReason".into()),
                        });
                        if self.turn_activity {
                            push_round_note(round_text, round_usage, decoded);
                            decoded.events.push(Native::Settled { interrupted: false });
                        }
                    }
                }
            }
            Err(error) => {
                tracing::warn!(%error, "ACP session/prompt failed");
                decoded.events.push(Native::Response {
                    op,
                    result: Err(error),
                });
                if self.turn_activity {
                    push_round_note(round_text, None, decoded);
                    decoded.events.push(Native::Settled { interrupted: false });
                }
            }
        }
    }
}

fn push_round_note(text: Option<String>, usage: Option<protocol::Usage>, decoded: &mut Decoded) {
    if let Some(note) = round_note(text, usage) {
        decoded.events.push(note);
    }
}

/// Map ACP `session/prompt` `result.usage` into normalized usage. Absent counters stay
/// `None`; an explicitly reported zero stays `Some(0)`. Context-window `usage_update`
/// (`used`/`size`) is never read here.
fn acp_usage(result: &Value) -> Option<protocol::Usage> {
    let usage = result.get("usage")?.as_object()?;
    let turn = protocol::Usage {
        input_tokens: u64_field(usage, "inputTokens"),
        output_tokens: u64_field(usage, "outputTokens"),
        cache_read_tokens: u64_field(usage, "cachedReadTokens"),
        cache_write_tokens: u64_field(usage, "cachedWriteTokens"),
        reasoning_tokens: u64_field(usage, "thoughtTokens"),
    };
    (turn != protocol::Usage::default()).then_some(turn)
}

/// Refuse an Agent-initiated request the Worker cannot honour. Permission prompts are
/// cancelled because there is no interactive user; filesystem/terminal requests are refused.
fn decline(method: &str, id: &Value) -> Vec<u8> {
    if method == "session/request_permission" {
        rpc_result(id, json!({"outcome": {"outcome": "cancelled"}}))
    } else {
        rpc_error(id)
    }
}

/// Assistant text from a content block, used by tests.
#[cfg(test)]
fn content_text(block: &Value) -> Option<&str> {
    if text(block, "type") != Some("text") {
        return None;
    }
    block.get("text").and_then(Value::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn decode(codec: &mut Codec, raw: Value) -> Decoded {
        codec.decode(&raw)
    }

    fn opened(load_session: bool) -> Codec {
        let mut codec = Codec::default();
        codec
            .negotiated(&json!({
                "protocolVersion": 1,
                "agentCapabilities": {"loadSession": load_session},
            }))
            .unwrap();
        codec
            .opened(&json!({"sessionId": "s1"}), Path::new("/task"))
            .unwrap();
        codec
    }

    #[test]
    fn handshake_and_prompt_framing_are_json_rpc_2() {
        let mut codec = Codec::default();
        let (_, bytes) = codec.request("initialize", Codec::initialize_params());
        assert_eq!(bytes.last(), Some(&b'\n'));
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["jsonrpc"], "2.0");
        assert_eq!(value["method"], "initialize");

        let mut codec = opened(false);
        let (bytes, staged) = codec.encode(2, &Command::Prompt("hi".into())).unwrap();
        assert!(!staged);
        let prompt: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(prompt["method"], "session/prompt");
        assert_eq!(prompt["params"]["sessionId"], "s1");
        assert_eq!(prompt["params"]["prompt"][0]["text"], "hi");
        let (bytes, staged) = codec.encode(3, &Command::Interrupt).unwrap();
        assert!(!staged);
        let cancel: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(cancel["method"], "session/cancel");
        assert!(cancel.get("id").is_none());
        assert!(codec.encode(4, &Command::Steer("x".into())).is_none());
        assert!(codec.encode(5, &Command::ClearQueue).is_none());
    }

    #[test]
    fn initialize_negotiation_validates_version_and_load_capability() {
        let mut codec = Codec::default();
        assert!(codec
            .negotiated(&json!({"protocolVersion": 2, "agentCapabilities": {}}))
            .is_err());
        assert!(codec.negotiated(&json!({"agentCapabilities": {}})).is_err());
        assert!(codec
            .negotiated(&json!({"protocolVersion": 1, "agentCapabilities": {}}))
            .is_ok());
        assert!(!codec.can_load);
        assert!(codec
            .negotiated(&json!({
                "protocolVersion": 1,
                "agentCapabilities": {"loadSession": true},
            }))
            .is_ok());
        assert!(codec.can_load);
    }

    #[test]
    fn prompt_response_settles_and_load_capable_agent_reuses_the_saved_session() {
        let mut codec = opened(true);
        let _ = codec.encode(7, &Command::Prompt("first".into()));
        let activity = decode(
            &mut codec,
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"DONE"}}}}),
        );
        assert_eq!(activity.events, vec![Native::TurnStarted]);
        let done = decode(
            &mut codec,
            json!({"jsonrpc":"2.0","id":1,"result":{"stopReason":"end_turn"}}),
        );
        assert_eq!(
            done.events,
            vec![
                Native::Response {
                    op: 7,
                    result: Ok(NativeReply::default())
                },
                Native::Note {
                    text: Some("DONE".into()),
                    usage: None
                },
                Native::Settled { interrupted: false }
            ]
        );
        // The next prompt is staged as session/load; replay updates do not open the turn.
        let (bytes, staged) = codec.encode(8, &Command::Prompt("second".into())).unwrap();
        assert!(staged, "session/load must not acknowledge the idle Append");
        let load: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(load["method"], "session/load");
        assert_eq!(load["params"]["sessionId"], "s1");
        assert_eq!(load["params"]["cwd"], "/task");
        let replay = decode(
            &mut codec,
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"first"}}}}),
        );
        assert!(replay.events.is_empty());
        let loaded = decode(&mut codec, json!({"jsonrpc":"2.0","id":2,"result":{}}));
        assert!(loaded.events.is_empty());
        assert_eq!(loaded.followups.len(), 1);
        assert_eq!(loaded.followups[0].0, 8);
        let prompt: Value = serde_json::from_slice(&loaded.followups[0].1).unwrap();
        assert_eq!(prompt["method"], "session/prompt");
        assert_eq!(prompt["params"]["prompt"][0]["text"], "second");
        let done = decode(
            &mut codec,
            json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"cancelled"}}),
        );
        assert_eq!(
            done.events.last(),
            Some(&Native::Settled { interrupted: true })
        );
    }

    #[test]
    fn an_agent_without_load_session_uses_session_prompt_directly() {
        let mut codec = opened(false);
        let _ = codec.encode(1, &Command::Prompt("first".into()));
        let _ = decode(
            &mut codec,
            json!({"jsonrpc":"2.0","id":1,"result":{"stopReason":"end_turn"}}),
        );
        let (bytes, staged) = codec.encode(2, &Command::Prompt("second".into())).unwrap();
        assert!(!staged);
        let prompt: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(prompt["method"], "session/prompt");
        assert_eq!(prompt["params"]["prompt"][0]["text"], "second");
    }

    #[test]
    fn a_load_error_rejects_the_staged_operation_without_a_prompt() {
        let mut codec = opened(true);
        let _ = codec.encode(1, &Command::Prompt("first".into()));
        let _ = decode(
            &mut codec,
            json!({"jsonrpc":"2.0","id":1,"result":{"stopReason":"end_turn"}}),
        );
        let (_, staged) = codec.encode(2, &Command::Prompt("second".into())).unwrap();
        assert!(staged);
        let failed = decode(
            &mut codec,
            json!({"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"load refused"}}),
        );
        assert_eq!(
            failed.events,
            vec![Native::Response {
                op: 2,
                result: Err("load refused".into())
            }]
        );
        assert!(failed.followups.is_empty());
    }

    #[test]
    fn metadata_wrong_session_and_missing_stop_reason_are_not_success() {
        let mut codec = opened(false);
        let _ = codec.encode(5, &Command::Prompt("p".into()));
        for record in [
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"available_commands_update","availableCommands":[]}}}),
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"current_mode_update","currentModeId":"code"}}}),
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"plan","entries":[]}}}),
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"other",
                "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"x"}}}}),
        ] {
            assert!(decode(&mut codec, record).events.is_empty());
        }
        let missing = decode(&mut codec, json!({"jsonrpc":"2.0","id":1,"result":{}}));
        assert_eq!(
            missing.events,
            vec![Native::Response {
                op: 5,
                result: Err("ACP session/prompt response is missing stopReason".into())
            }],
            "a rejected/malformed prompt without evidence does not settle a Round"
        );
    }

    #[test]
    fn agent_requests_are_declined_without_blocking() {
        let mut codec = opened(false);
        let permission = decode(
            &mut codec,
            json!({"jsonrpc":"2.0","id":9,"method":"session/request_permission","params":{}}),
        );
        let reply: Value = serde_json::from_slice(&permission.replies[0]).unwrap();
        assert_eq!(reply["result"]["outcome"]["outcome"], "cancelled");
        let fs = decode(
            &mut codec,
            json!({"jsonrpc":"2.0","id":10,"method":"fs/read_text_file","params":{}}),
        );
        let reply: Value = serde_json::from_slice(&fs.replies[0]).unwrap();
        assert_eq!(reply["error"]["code"], -32601);
    }

    #[test]
    fn content_blocks_are_read_only_when_typed_as_text() {
        assert_eq!(
            content_text(&json!({"type": "text", "text": "hello"})),
            Some("hello")
        );
        assert_eq!(content_text(&json!({"type": "image", "data": "x"})), None);
    }

    fn fixture_events(raw: &str) -> Vec<Native> {
        let mut codec = opened(false);
        // The fixture streams carry the prompt response as JSON-RPC id 5.
        codec.next_id = 4;
        let (_, staged) = codec.encode(1, &Command::Prompt("go".into())).unwrap();
        assert!(!staged);
        let mut events = Vec::new();
        for line in raw.lines().filter(|line| !line.trim().is_empty()) {
            let record: Value = serde_json::from_str(line).unwrap();
            let decoded = codec.decode(&record);
            assert!(decoded.replies.is_empty());
            assert!(decoded.followups.is_empty());
            events.extend(decoded.events);
        }
        events
    }

    fn round_note(events: &[Native]) -> (Option<String>, Option<protocol::Usage>) {
        events
            .iter()
            .rev()
            .find_map(|event| match event {
                Native::Note { text, usage } if text.is_some() || usage.is_some() => {
                    Some((text.clone(), *usage))
                }
                _ => None,
            })
            .expect("Round Result/Usage note")
    }

    #[test]
    fn opencode_fixture_maps_result_usage_and_final_message() {
        let events = fixture_events(include_str!("../../../tests/fixtures/acp/opencode.jsonl"));
        let (text, usage) = round_note(&events);
        assert_eq!(text.as_deref(), Some("Listed files."));
        assert_eq!(
            usage,
            Some(protocol::Usage {
                input_tokens: Some(120),
                output_tokens: Some(30),
                cache_read_tokens: Some(40),
                cache_write_tokens: Some(5),
                reasoning_tokens: Some(7),
            })
        );
        assert!(events.contains(&Native::Settled { interrupted: false }));
    }

    #[test]
    fn claude_fixture_keeps_final_message_and_reported_zero_usage() {
        let events = fixture_events(include_str!("../../../tests/fixtures/acp/claude.jsonl"));
        let (text, usage) = round_note(&events);
        assert_eq!(text.as_deref(), Some("The config is safe."));
        assert_eq!(
            usage,
            Some(protocol::Usage {
                input_tokens: Some(50),
                output_tokens: Some(10),
                cache_read_tokens: Some(20),
                cache_write_tokens: Some(0),
                reasoning_tokens: None,
            })
        );
    }

    #[test]
    fn goose_fixture_ignores_context_usage_update_and_absent_counters() {
        let events = fixture_events(include_str!("../../../tests/fixtures/acp/goose.jsonl"));
        let (text, usage) = round_note(&events);
        assert_eq!(text.as_deref(), Some("Done."));
        assert_eq!(
            usage,
            Some(protocol::Usage {
                input_tokens: Some(70),
                output_tokens: Some(12),
                cache_read_tokens: None,
                cache_write_tokens: None,
                reasoning_tokens: None,
            })
        );
    }

    #[test]
    fn codex_fixture_excludes_leading_warnings_and_progress_from_round_result() {
        let events = fixture_events(include_str!("../../../tests/fixtures/acp/codex.jsonl"));
        let (text, usage) = round_note(&events);
        assert_eq!(text.as_deref(), Some("Final answer."));
        assert_eq!(
            usage,
            Some(protocol::Usage {
                input_tokens: Some(100),
                output_tokens: Some(20),
                cache_read_tokens: Some(0),
                cache_write_tokens: None,
                reasoning_tokens: Some(5),
            })
        );
    }

    #[test]
    fn dsh_kimi_fixture_uses_last_attributed_block_without_message_ids() {
        let events = fixture_events(include_str!("../../../tests/fixtures/acp/dsh_kimi.jsonl"));
        let (text, usage) = round_note(&events);
        assert_eq!(text.as_deref(), Some("Kimi result."));
        assert_eq!(
            usage,
            Some(protocol::Usage {
                input_tokens: Some(9),
                output_tokens: None,
                cache_read_tokens: None,
                cache_write_tokens: None,
                reasoning_tokens: None,
            })
        );
    }

    #[test]
    fn replayed_prompt_completion_fences_late_live_updates() {
        let mut codec = opened(false);
        codec.replay_active_decoded(&json!({"id":7,"result":{"stopReason":"end_turn"}}));
        assert!(!codec.prompt_in_flight);
        assert!(codec.decode(&json!({"method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"late"}}}})).events.is_empty());
    }

    #[test]
    fn unattributed_blocks_do_not_span_attributed_chunks_of_the_same_message() {
        let mut codec = opened(false);
        codec.append_message("warning", None);
        codec.append_message("working", Some("a"));
        codec.append_message("unrelated", None);
        codec.append_message("...", Some("a"));
        codec.append_message("final ", None);
        codec.append_message("answer", None);
        assert_eq!(codec.final_message_text().as_deref(), Some("final answer"));
    }

    #[test]
    fn a_later_unattributed_block_wins_after_an_attributed_block_and_tool_boundary() {
        let mut codec = opened(false);
        let _ = codec.encode(1, &Command::Prompt("go".into()));
        let mut events = Vec::new();
        for record in [
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"agent_message_chunk","messageId":"msg-progress",
                    "content":{"type":"text","text":"Inspecting the file."}}}}),
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Read",
                    "kind":"read","status":"completed"}}}),
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"agent_message_chunk",
                    "content":{"type":"text","text":"Unattributed final answer."}}}}),
            json!({"jsonrpc":"2.0","id":1,"result":{"stopReason":"end_turn"}}),
        ] {
            events.extend(decode(&mut codec, record).events);
        }
        let (text, _) = round_note(&events);
        assert_eq!(text.as_deref(), Some("Unattributed final answer."));
    }

    #[test]
    fn a_leading_unattributed_warning_is_excluded_by_a_later_attributed_final() {
        let mut codec = opened(false);
        let _ = codec.encode(1, &Command::Prompt("go".into()));
        let mut events = Vec::new();
        for record in [
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"agent_message_chunk",
                    "content":{"type":"text","text":"Warning: leading notice\n"}}}}),
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"agent_message_chunk","messageId":"msg-final",
                    "content":{"type":"text","text":"Final answer."}}}}),
            json!({"jsonrpc":"2.0","id":1,"result":{"stopReason":"end_turn"}}),
        ] {
            events.extend(decode(&mut codec, record).events);
        }
        let (text, _) = round_note(&events);
        assert_eq!(text.as_deref(), Some("Final answer."));
    }

    #[test]
    fn usage_only_result_and_absent_usage_are_distinguished() {
        let mut codec = opened(false);
        let _ = codec.encode(1, &Command::Prompt("go".into()));
        let usage_only = decode(
            &mut codec,
            json!({"jsonrpc":"2.0","id":1,"result":{"stopReason":"end_turn",
                "usage":{"outputTokens":3}}}),
        );
        assert_eq!(
            usage_only.events,
            vec![
                Native::Response {
                    op: 1,
                    result: Ok(NativeReply::default())
                },
                Native::Note {
                    text: None,
                    usage: Some(protocol::Usage {
                        output_tokens: Some(3),
                        ..protocol::Usage::default()
                    }),
                },
                Native::Settled { interrupted: false },
            ]
        );
        let _ = codec.encode(2, &Command::Prompt("go".into()));
        let absent = decode(
            &mut codec,
            json!({"jsonrpc":"2.0","id":2,"result":{"stopReason":"end_turn"}}),
        );
        assert!(absent
            .events
            .iter()
            .all(|event| !matches!(event, Native::Note { .. })));
    }
}
