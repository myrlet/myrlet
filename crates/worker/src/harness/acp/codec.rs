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

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::harness::codec::{line, rpc, rpc_error, rpc_request, rpc_result, text, Decoded, Rpc};
use crate::harness::state::{Command, Native, Op};

mod output;

use output::TurnText;

#[derive(Debug, Default)]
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
    text: TurnText,
}

#[derive(Debug)]
enum Pending {
    Prompt(Op),
    Load { op: Op, message: String },
}

/// History-derived ACP protocol state persisted at a Round boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::harness) struct RecoveryState {
    next_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cwd: Option<PathBuf>,
    can_load: bool,
    needs_load: bool,
}

impl Codec {
    pub(in crate::harness) fn recovery_state(&self) -> RecoveryState {
        RecoveryState {
            next_id: self.next_id,
            session_id: self.session_id.clone(),
            cwd: self.cwd.clone(),
            can_load: self.can_load,
            needs_load: self.needs_load,
        }
    }

    pub(in crate::harness) fn from_recovery(state: RecoveryState) -> Self {
        Self {
            next_id: state.next_id,
            session_id: state.session_id,
            cwd: state.cwd,
            can_load: state.can_load,
            needs_load: state.needs_load,
            ..Self::default()
        }
    }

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
        self.can_load = super::supports_load(result);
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
                let fresh = id > self.next_id;
                self.next_id = self.next_id.max(id);
                let terminal = result.is_ok_and(|value| text(value, "stopReason").is_some());
                if self.needs_load && !terminal {
                    // History precedes the load response. A rejected load starts no prompt.
                    if fresh && result.is_ok_and(Value::is_object) {
                        self.needs_load = false;
                    }
                    return decoded;
                }
                if terminal || result.is_err() {
                    self.finish_recovered_prompt(result, &mut decoded);
                }
                decoded
            }
            Rpc::Notification {
                method: "session/update",
            } => {
                if self.needs_load {
                    return decoded;
                }
                // Metadata or a different Session cannot reopen a settled prompt.
                self.prompt_in_flight = true;
                let update = self.decode(record);
                self.prompt_in_flight = self.turn_activity;
                update
            }
            _ => self.decode(record),
        }
    }

    fn finish_recovered_prompt(&mut self, result: Result<&Value, &str>, decoded: &mut Decoded) {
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
                self.text = TurnText::default();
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
        self.prompt_started();
        bytes
    }

    pub(in crate::harness) fn prompt_started(&mut self) {
        self.needs_load = false;
        self.prompt_in_flight = true;
    }

    pub fn decode(&mut self, record: &Value) -> Decoded {
        let mut decoded = Decoded::default();
        match rpc(record) {
            Rpc::Request { method, id } => decoded.replies.push(decline(method, id)),
            Rpc::Notification { method } => {
                self.notification(method, record, &mut decoded);
            }
            // An empty object is a valid session/load result. A scalar, array or
            // null must not consume the staged request or release the prompt.
            Rpc::Response {
                id,
                result: Ok(value),
            } if !value.is_object()
                && matches!(self.pending.get(&id), Some(Pending::Load { .. })) => {}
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
                            result: Err(error.to_owned()),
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
                    && result.map_or(true, |value| text(value, "stopReason").is_some()) =>
                {
                    self.finish_recovered_prompt(result, &mut decoded);
                }
                None => decoded
                    .rpc
                    .push((id, result.cloned().map_err(str::to_owned))),
            },
            Rpc::Ignored => {}
        }
        decoded
    }

    fn notification(&mut self, method: &str, record: &Value, decoded: &mut Decoded) {
        if method != "session/update" || !self.prompt_in_flight {
            return;
        }
        let Some((kind, update)) =
            super::session_update(record.get("params"), self.session_id.as_deref())
        else {
            return;
        };
        match kind {
            "tool_call" | "tool_call_update" => self.text.close_message_boundary(),
            "agent_message_chunk" => {
                if let Some(chunk) = update
                    .get("content")
                    .and_then(|content| text(content, "text"))
                {
                    let message_id = update
                        .get("messageId")
                        .and_then(Value::as_str)
                        .filter(|id| !id.trim().is_empty());
                    self.text.append_message(chunk, message_id);
                }
            }
            "agent_thought_chunk" => {}
            _ => return, // Metadata never opens a Round.
        }
        if !self.turn_activity {
            self.turn_activity = true;
            decoded.events.push(Native::TurnStarted);
        }
    }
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

#[cfg(test)]
mod tests;
