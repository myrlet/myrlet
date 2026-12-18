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
use crate::harness::codec::{line, text, Decoded};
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
    /// Assistant text accumulated for the active turn's Round Result.
    turn_text: TextAccum,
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
            turn_text: TextAccum::new(protocol::MAX_OUTPUT_TEXT_BYTES),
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
        self.next_id += 1;
        let id = self.next_id;
        let record = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        (id, line(&record))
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
        let id = text(result, "sessionId")?;
        self.session_id = Some(id.to_owned());
        self.cwd = Some(cwd.to_path_buf());
        self.session_id.as_deref()
    }

    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    /// Frame one command. `true` marks a staged `session/load` write whose success is not
    /// yet delivery of the prompt and must not acknowledge an idle Append.
    pub fn encode(&mut self, op: Op, command: &Command) -> Option<(Vec<u8>, bool)> {
        let session = self.session_id.clone()?;
        match command {
            Command::Prompt(message) => {
                self.turn_text.clear();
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
        let id = record.get("id").filter(|id| !id.is_null());
        match (text(record, "method"), id) {
            (Some(method), Some(id)) => decoded.replies.push(decline(method, id)),
            (Some(method), None) => self.notification(method, record, &mut decoded),
            (None, Some(id)) => {
                let result = match record.get("error") {
                    Some(error) => Err(text(error, "message").unwrap_or("error").to_owned()),
                    None => Ok(record.get("result").cloned().unwrap_or(Value::Null)),
                };
                let Some(id) = id.as_i64() else {
                    return decoded;
                };
                match self.pending.remove(&id) {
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
                    None => decoded.rpc.push((id, result)),
                }
            }
            (None, None) => {}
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
        if kind == "agent_message_chunk" {
            if let Some(chunk) = update
                .get("content")
                .and_then(|content| content.get("text"))
                .and_then(Value::as_str)
            {
                self.turn_text.push(chunk);
            }
        }
        if !self.turn_activity {
            self.turn_activity = true;
            decoded.events.push(Native::TurnStarted);
        }
    }

    fn prompt_finished(&mut self, op: Op, result: Result<Value, String>, decoded: &mut Decoded) {
        self.prompt_in_flight = false;
        self.needs_load = self.can_load;
        match result {
            Ok(value) => match text(&value, "stopReason").filter(|stop| !stop.trim().is_empty()) {
                Some(stop) => {
                    let interrupted = stop == "cancelled";
                    decoded.events.push(Native::Response {
                        op,
                        result: Ok(NativeReply::default()),
                    });
                    if let Some(text) = self.turn_text.preview() {
                        decoded.events.push(Native::Note {
                            text: Some(text),
                            usage: None,
                        });
                    }
                    decoded.events.push(Native::Settled { interrupted });
                }
                None => {
                    tracing::warn!("ACP session/prompt response is missing stopReason");
                    decoded.events.push(Native::Response {
                        op,
                        result: Err("ACP session/prompt response is missing stopReason".into()),
                    });
                    if self.turn_activity {
                        if let Some(text) = self.turn_text.preview() {
                            decoded.events.push(Native::Note {
                                text: Some(text),
                                usage: None,
                            });
                        }
                        decoded.events.push(Native::Settled { interrupted: false });
                    }
                }
            },
            Err(error) => {
                tracing::warn!(%error, "ACP session/prompt failed");
                decoded.events.push(Native::Response {
                    op,
                    result: Err(error),
                });
                if self.turn_activity {
                    if let Some(text) = self.turn_text.preview() {
                        decoded.events.push(Native::Note {
                            text: Some(text),
                            usage: None,
                        });
                    }
                    decoded.events.push(Native::Settled { interrupted: false });
                }
            }
        }
    }
}

/// Refuse an Agent-initiated request the Worker cannot honour. Permission prompts are
/// cancelled because there is no interactive user; filesystem/terminal requests are refused.
fn decline(method: &str, id: &Value) -> Vec<u8> {
    let record = if method == "session/request_permission" {
        json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": {"outcome": "cancelled"}}})
    } else {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": -32601,
                "message": "Myrlet does not answer this request",
            },
        })
    };
    line(&record)
}

/// Assistant text from a content block, used by tests.
#[cfg(test)]
pub(super) fn content_text(block: &Value) -> Option<&str> {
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
}
