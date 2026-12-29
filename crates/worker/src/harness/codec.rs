//! Per-Harness native framing: encode protocol-neutral [`Command`]s and decode stdout
//! records into [`Native`] observations. Provider details stay inside these modules.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::state::{Command, Native, Op};
use super::{acp, claude, codex, pi, HarnessKind};

/// What one stdout record meant to the driver.
#[derive(Debug, Default, PartialEq)]
pub struct Decoded {
    pub events: Vec<Native>,
    /// Answers to server-initiated requests the Worker cannot honour (decline/cancel/error).
    pub replies: Vec<Vec<u8>>,
    /// Worker-initiated follow-up frames tied to an [`Op`] (ACP prompt after `session/load`);
    /// the driver writes each and feeds its result back into the state machine.
    pub followups: Vec<(super::state::Op, Vec<u8>)>,
    /// JSON-RPC responses to requests no [`Op`] owns (the Codex handshake).
    pub rpc: Vec<(i64, Result<Value, String>)>,
}

/// One encoded command and whether it is a staged preliminary frame whose write must not
/// yet acknowledge the operation (ACP `session/load`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Encoded {
    pub bytes: Vec<u8>,
    pub staged: bool,
}

#[derive(Debug)]
pub enum Codec {
    Pi(pi::codec::Codec),
    Claude(claude::codec::Codec),
    Codex(codex::codec::Codec),
    Acp(acp::codec::Codec),
}

impl Codec {
    /// Frame one JSON-RPC handshake request; `None` for a codec without a JSON-RPC
    /// handshake (Claude, Pi).
    pub fn request(&mut self, method: &str, params: Value) -> Option<(i64, Vec<u8>)> {
        match self {
            Self::Codex(codec) => Some(codec.request(method, params)),
            Self::Acp(codec) => Some(codec.request(method, params)),
            Self::Pi(_) | Self::Claude(_) => None,
        }
    }

    /// Frame `command`; `None` when the Harness has no active turn to address.
    pub fn encode(&mut self, op: Op, command: &Command) -> Option<Encoded> {
        let plain = |bytes: Vec<u8>| Encoded {
            bytes,
            staged: false,
        };
        match self {
            Self::Pi(codec) => Some(plain(codec.encode(op, command))),
            Self::Claude(codec) => codec.encode(op, command).map(plain),
            Self::Codex(codec) => codec.encode(op, command).map(plain),
            Self::Acp(codec) => codec
                .encode(op, command)
                .map(|(bytes, staged)| Encoded { bytes, staged }),
        }
    }

    pub fn decode(&mut self, record: &[u8]) -> Decoded {
        // Malformed or non-object records are raw output only, never protocol.
        let Ok(value) = serde_json::from_slice::<Value>(record) else {
            return Decoded::default();
        };
        self.decode_value(&value)
    }

    pub(crate) fn decode_value(&mut self, value: &Value) -> Decoded {
        if !value.is_object() {
            return Decoded::default();
        }
        match self {
            Self::Pi(codec) => codec.decode(value),
            Self::Claude(codec) => codec.decode(value),
            Self::Codex(codec) => codec.decode(value),
            Self::Acp(codec) => codec.decode(value),
        }
    }
}

/// Replay-aware wrapper used only when a new Worker rebuilds a live driver from the
/// already-persisted native stdout of a surviving execution. It reconstructs the native
/// handshake state the previous process held in memory so later control writes address the
/// same Session/thread, and decodes historical records without performing any I/O.
pub struct RecoveryCodec {
    codec: Codec,
    handshake: RecoveryHandshake,
}

enum RecoveryHandshake {
    None,
    Codex {
        init_request: Option<i64>,
        thread_request: i64,
        opened: bool,
    },
    Acp {
        init_request: i64,
        startup: Option<Op>,
        session_request: Option<i64>,
        model_request: Option<i64>,
        cwd: PathBuf,
        model: Option<String>,
        opened: bool,
    },
}

impl RecoveryCodec {
    pub fn new(kind: HarnessKind, cwd: &Path, model: Option<&str>, startup: Option<Op>) -> Self {
        match kind {
            HarnessKind::Codex => {
                let mut codec = codex::codec::Codec::default();
                let (init_request, _) =
                    codec.request("initialize", codex::codec::Codec::initialize_params());
                let (method, params) = codex::codec::Codec::open_params(cwd, model);
                let (thread_request, _) = codec.request(method, params);
                Self {
                    codec: Codec::Codex(codec),
                    handshake: RecoveryHandshake::Codex {
                        init_request: Some(init_request),
                        thread_request,
                        opened: false,
                    },
                }
            }
            HarnessKind::Acp => {
                let mut codec = acp::codec::Codec::default();
                let (init_request, _) =
                    codec.request("initialize", acp::codec::Codec::initialize_params());
                Self {
                    codec: Codec::Acp(codec),
                    handshake: RecoveryHandshake::Acp {
                        init_request,
                        startup,
                        session_request: None,
                        model_request: None,
                        cwd: cwd.to_path_buf(),
                        model: model.map(str::to_owned),
                        opened: false,
                    },
                }
            }
            HarnessKind::Claude => Self {
                codec: Codec::Claude(claude::codec::Codec::default()),
                handshake: RecoveryHandshake::None,
            },
            HarnessKind::Pi => Self {
                codec: Codec::Pi(pi::codec::Codec::default()),
                handshake: RecoveryHandshake::None,
            },
        }
    }

    /// Decode one historical record and return the protocol-neutral native observations.
    pub fn decode(&mut self, record: &Value) -> Vec<Native> {
        if !record.is_object() {
            return Vec::new();
        }
        match &mut self.handshake {
            RecoveryHandshake::None => self.codec.decode_value(record).events,
            RecoveryHandshake::Codex {
                thread_request,
                init_request,
                opened,
            } => {
                let Decoded {
                    mut events, rpc, ..
                } = self.codec.decode_value(record);
                if let Some(pending) = *init_request {
                    if rpc
                        .iter()
                        .any(|(id, result)| *id == pending && result.is_ok())
                    {
                        *init_request = None;
                    }
                    return Vec::new();
                }
                let Codec::Codex(codec) = &mut self.codec else {
                    return events;
                };
                for (id, result) in rpc {
                    if *opened {
                        if codec.replay_turn_response(id, result) {
                            events.push(Native::TurnStarted);
                        }
                    } else if id == *thread_request {
                        *opened = result.is_ok_and(|value| codec.opened(&value).is_some());
                        break;
                    }
                }
                events
            }
            RecoveryHandshake::Acp {
                init_request,
                startup,
                session_request,
                model_request,
                cwd,
                model,
                opened,
            } => {
                let Codec::Acp(codec) = &mut self.codec else {
                    return Vec::new();
                };
                if !*opened {
                    let decoded = codec.decode(record);
                    for (id, result) in decoded.rpc {
                        let Ok(value) = result else { continue };
                        if id == *init_request {
                            if session_request.is_none() && codec.negotiated(&value).is_ok() {
                                let params = acp::codec::Codec::new_session_params(cwd);
                                *session_request = Some(codec.request("session/new", params).0);
                            }
                            continue;
                        }
                        if Some(id) != *session_request {
                            continue;
                        }
                        let Some(session) = codec.opened(&value, cwd) else {
                            continue;
                        };
                        *opened = true;
                        if let Some(model) = model.as_deref() {
                            let params =
                                serde_json::json!({"sessionId": session, "modelId": model});
                            *model_request = Some(codec.request("session/set_model", params).0);
                        } else if let Some(op) = *startup {
                            codec.resume_startup(op);
                        }
                        break;
                    }
                    return decoded.events;
                }
                if model_request.is_some()
                    && record.get("id").and_then(Value::as_i64) == *model_request
                {
                    if let Rpc::Response { result, .. } = rpc(record) {
                        if result.is_ok() {
                            *model_request = None;
                            if let Some(op) = *startup {
                                codec.resume_startup(op);
                            }
                        }
                        return Vec::new();
                    }
                }
                if startup.is_some() {
                    codec.decode(record).events
                } else {
                    codec.replay_active_decoded(record).events
                }
            }
        }
    }

    pub fn begin_round(&mut self) {
        if let Codec::Codex(codec) = &mut self.codec {
            codec.begin_round();
        }
    }

    /// Never advertise a live control channel without the Session it would address.
    pub fn into_codec(mut self) -> Option<Codec> {
        match &mut self.codec {
            Codec::Acp(codec) => codec.resume_requests(),
            Codec::Codex(codec) => codec.resume_requests(),
            _ => {}
        }
        match self.handshake {
            RecoveryHandshake::None
            | RecoveryHandshake::Codex { opened: true, .. }
            | RecoveryHandshake::Acp {
                opened: true,
                model_request: None,
                ..
            } => Some(self.codec),
            _ => None,
        }
    }
}

/// One JSON record terminated by LF.
pub fn line(value: &Value) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(value).unwrap_or_default();
    bytes.push(b'\n');
    bytes
}

/// One decoded JSON-RPC 2.0 envelope shared by the Codex and ACP codecs.
pub(super) enum Rpc<'a> {
    /// A server-initiated request the Worker must decline or refuse.
    Request { method: &'a str, id: &'a Value },
    /// A server notification carrying no id.
    Notification { method: &'a str },
    /// A response to a Worker request with an integer id.
    Response {
        id: i64,
        result: Result<Value, String>,
    },
    /// A record that is not a usable JSON-RPC message.
    Ignored,
}

/// Classify one native record's JSON-RPC envelope; `error.message` is the error text.
pub(super) fn rpc(record: &Value) -> Rpc<'_> {
    // Codex can omit the version. A malformed envelope must not consume a pending
    // request, acknowledge a turn, or release a staged ACP prompt.
    if record
        .get("jsonrpc")
        .is_some_and(|version| version != "2.0")
    {
        return Rpc::Ignored;
    }
    let id = record.get("id");
    let result = record.get("result");
    let error = record.get("error");
    if let Some(method) = record.get("method") {
        let Some(method) = method.as_str() else {
            return Rpc::Ignored;
        };
        if result.is_some() || error.is_some() {
            return Rpc::Ignored;
        }
        return match id {
            None => Rpc::Notification { method },
            Some(id) if id.is_string() || id.is_number() => Rpc::Request { method, id },
            _ => Rpc::Ignored,
        };
    }
    let Some(id) = id.and_then(Value::as_i64) else {
        return Rpc::Ignored;
    };
    let result = match (result, error) {
        // An explicit null result is valid; a missing result is not.
        (Some(value), None) => Ok(value.clone()),
        (None, Some(error)) => {
            let Some(message) = text(error, "message") else {
                return Rpc::Ignored;
            };
            Err(message.to_owned())
        }
        _ => return Rpc::Ignored,
    };
    Rpc::Response { id, result }
}

/// A previous Worker may have sent requests with no response yet in the capture.
/// Skip ahead into a fresh range on each restart, keeping integer IDs exact in JS.
/// Do not let an implausibly large response ID exhaust the native counter.
pub(super) fn recovered_id_base(observed: i64) -> i64 {
    // A negative or huge replayed id must not overflow the addition (debug panic) or
    // leave the exact-integer range JSON-RPC peers implemented in JS can address.
    let observed = observed.clamp(0, 1 << 52);
    let entropy = (uuid::Uuid::new_v4().as_u128() & ((1 << 40) - 1)) as i64;
    let gap = entropy.saturating_add(1 << 20);
    observed.saturating_add(gap)
}

/// Frame one JSON-RPC 2.0 request, advancing the codec's monotone request id.
pub(super) fn rpc_request(next_id: &mut i64, method: &str, params: Value) -> (i64, Vec<u8>) {
    // Wrapping to a negative id would collide with nothing we allocated, but it panics
    // in debug and is not a JSON number every peer accepts. Stay on the last id instead.
    *next_id = next_id.saturating_add(1);
    let id = *next_id;
    let record =
        serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    (id, line(&record))
}

/// A JSON-RPC result answer to a server-initiated request.
pub(super) fn rpc_result(id: &Value, result: Value) -> Vec<u8> {
    line(&serde_json::json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// A JSON-RPC error answer for a server-initiated request the Worker cannot honour.
pub(super) fn rpc_error(id: &Value) -> Vec<u8> {
    line(&serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": -32601,
            "message": "Myrlet does not answer this request",
        },
    }))
}

/// A Round note, emitted only when it carries a result or usage observation.
pub(super) fn round_note(text: Option<String>, usage: Option<protocol::Usage>) -> Option<Native> {
    (text.is_some() || usage.is_some()).then_some(Native::Note { text, usage })
}

/// A string field of a JSON object, shared with the Activity parsers.
pub(crate) use crate::activity::value_field as text;

#[cfg(test)]
mod tests;
