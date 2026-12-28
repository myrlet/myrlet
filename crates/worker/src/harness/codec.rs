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
        match &mut self.handshake {
            RecoveryHandshake::None => self.codec.decode_value(record).events,
            RecoveryHandshake::Codex {
                thread_request,
                init_request,
                opened,
            } => {
                let decoded = self.codec.decode_value(record);
                let mut events = decoded.events;
                let mut rpc = decoded.rpc;
                if let Some(pending) = *init_request {
                    if rpc
                        .iter()
                        .any(|(id, result)| *id == pending && result.is_ok())
                    {
                        *init_request = None;
                    }
                    return Vec::new();
                }
                if !*opened {
                    if let Some((_, Ok(value))) = rpc.iter().find(|(id, _)| *id == *thread_request)
                    {
                        if let Codec::Codex(codec) = &mut self.codec {
                            *opened = codec.opened(value).is_some();
                        }
                    }
                    return events;
                }
                if let Codec::Codex(codec) = &mut self.codec {
                    for (id, result) in rpc.drain(..) {
                        if codec.replay_turn_response(id, result) {
                            events.push(Native::TurnStarted);
                        }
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
                if !*opened {
                    let decoded = self.codec.decode_value(record);
                    let events = decoded.events;
                    let mut rpc = decoded.rpc;
                    for (id, result) in rpc.drain(..) {
                        if id == *init_request {
                            let Ok(value) = result else { continue };
                            let Codec::Acp(codec) = &mut self.codec else {
                                continue;
                            };
                            // A duplicated initialize result must not allocate a second
                            // session/new id; the real session response would then never match.
                            if session_request.is_none() && codec.negotiated(&value).is_ok() {
                                let (session_id, _) = codec.request(
                                    "session/new",
                                    acp::codec::Codec::new_session_params(cwd),
                                );
                                *session_request = Some(session_id);
                            }
                        } else if Some(id) == *session_request {
                            let Ok(value) = result else { continue };
                            let Codec::Acp(codec) = &mut self.codec else {
                                continue;
                            };
                            if !*opened && codec.opened(&value, cwd).is_some() {
                                *opened = true;
                                if let Some(model) = model.as_deref() {
                                    let Some(session) = codec.session_id().map(str::to_owned)
                                    else {
                                        continue;
                                    };
                                    let (model_id, _) = codec.request(
                                        "session/set_model",
                                        serde_json::json!({
                                            "sessionId": session,
                                            "modelId": model,
                                        }),
                                    );
                                    *model_request = Some(model_id);
                                } else if let Some(op) = *startup {
                                    codec.resume_startup(op);
                                }
                            }
                        }
                        // Handshake acknowledgements carry no native machine event.
                    }
                    return events;
                }
                if let Some(pending) = *model_request {
                    if let Rpc::Response { id, result } = rpc(record) {
                        if id == pending {
                            // Only this response is the model gate. An error keeps the
                            // codec closed; a success resumes the startup prompt.
                            if result.is_ok() {
                                *model_request = None;
                                if let (Some(op), Codec::Acp(codec)) = (*startup, &mut self.codec) {
                                    codec.resume_startup(op);
                                }
                            }
                            return Vec::new();
                        }
                    }
                    // A session update persisted before set_model's ack is not the ack.
                    // Dropping it used to discard the only copy of that observation.
                }
                if startup.is_some() {
                    return self.codec.decode_value(record).events;
                }
                match &mut self.codec {
                    Codec::Acp(codec) => codec.replay_active_decoded(record).events,
                    _ => Vec::new(),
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
        (None, Some(error)) => match text(error, "message") {
            Some(message) => Err(message.to_owned()),
            None => return Rpc::Ignored,
        },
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
mod tests {
    use serde_json::json;

    use super::*;
    use crate::harness::state::Native;
    use protocol::Usage;

    #[test]
    fn replay_requires_an_open_session_and_resumes_after_seen_rpc_ids() {
        for kind in [HarnessKind::Acp, HarnessKind::Codex] {
            let new = || RecoveryCodec::new(kind, Path::new("."), None, None);
            assert!(new().into_codec().is_none());
            let mut missing_init = new();
            missing_init.decode(&json!({"id":2,"result":{"sessionId":"s","thread":{"id":"t"}}}));
            assert!(missing_init.into_codec().is_none());
            let mut bad = new();
            bad.decode(&json!({"id":1,"result":{"protocolVersion":1}}));
            bad.decode(&json!({"id":2,"result":{}}));
            assert!(bad.into_codec().is_none());
            let mut blank = new();
            blank.decode(&json!({"id":1,"result":{"protocolVersion":1}}));
            blank.decode(&json!({"id":2,"result":{"sessionId":" ","thread":{"id":" "}}}));
            assert!(blank.into_codec().is_none());
            let mut replay = new();
            replay.decode(&json!({"id":1,"result":{"protocolVersion":1}}));
            replay.decode(&json!({"id":2,"result":{"sessionId":"s","thread":{"id":"t"}}}));
            replay.decode(&json!({"id":12,"result":{"stopReason":"end_turn"}}));
            replay.decode(&json!({"id":7,"result":{}}));
            replay.decode(&json!({"method":"server/request", "id":99}));
            let mut live = replay.into_codec().expect("recovered session");
            let frame = live.encode(1, &Command::Prompt("next".into())).unwrap();
            let next = serde_json::from_slice::<Value>(&frame.bytes).unwrap()["id"]
                .as_i64()
                .unwrap();
            assert!(next > 12 && next < 1 << 53);
        }
    }

    #[test]
    fn a_late_pre_restart_ack_cannot_accept_a_different_steer() {
        let mut replay = RecoveryCodec::new(HarnessKind::Codex, Path::new("."), None, None);
        replay.decode(&json!({"id":1,"result":{}}));
        replay.decode(&json!({"id":2,"result":{"thread":{"id":"t"}}}));
        replay.decode(&json!({"id":3,"result":{"turn":{"id":"turn"}}}));
        // The previous Worker wrote id 4 but no answer was present at the scan boundary.
        let mut live = replay.into_codec().unwrap();
        let request = live.encode(1, &Command::Steer("new".into())).unwrap();
        let sent: Value = serde_json::from_slice(&request.bytes).unwrap();
        let late = live.decode_value(&json!({"id":4,"result":{}}));
        assert!(late.events.is_empty());
        let refused = live.decode_value(&json!({"id":sent["id"],"error":{"message":"busy"}}));
        assert!(matches!(
            refused.events.as_slice(),
            [Native::Response {
                op: 1,
                result: Err(_)
            }]
        ));
    }

    #[test]
    fn acp_prompt_settles_when_the_terminal_response_arrives_after_replay() {
        let mut replay = RecoveryCodec::new(HarnessKind::Acp, Path::new("."), None, None);
        replay.decode(&json!({"id":1,"result":{"protocolVersion":1}}));
        replay.decode(&json!({"id":2,"result":{"sessionId":"s"}}));
        replay.decode(&json!({"method":"session/update", "params":{"sessionId":"s",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"answer"}}}}));
        let mut live = replay.into_codec().unwrap();
        let terminal = json!({"id":3,"result":{"stopReason":"end_turn"}});
        let events = live.decode_value(&terminal).events;
        assert!(events
            .iter()
            .any(|e| matches!(e, Native::Note {text:Some(t),..} if t == "answer")));
        assert_eq!(events.last(), Some(&Native::Settled { interrupted: false }));
        assert!(live.decode_value(&terminal).events.is_empty());
        let _ = live.encode(1, &Command::Prompt("another".into())).unwrap();
        assert!(live.decode_value(&terminal).events.is_empty());
    }

    #[test]
    fn replay_cannot_offer_acp_control_before_the_requested_model_is_confirmed() {
        let mut replay = RecoveryCodec::new(HarnessKind::Acp, Path::new("."), Some("model"), None);
        replay.decode(&json!({"id":1,"result":{"protocolVersion":1}}));
        replay.decode(&json!({"id":2,"result":{"sessionId":"s"}}));
        replay.decode(&json!({"id":3,"error":{"message":"rejected"}}));
        assert!(replay.into_codec().is_none());
    }

    #[test]
    fn rpc_envelope_classifies_requests_notifications_responses_and_noise() {
        match rpc(&json!({
            "id": "srv-1",
            "method": "session/request_permission",
            "params": {},
        })) {
            Rpc::Request { method, id } => {
                assert_eq!(method, "session/request_permission");
                assert_eq!(id, &json!("srv-1"));
            }
            _ => panic!("a method with an id is a server request"),
        }
        assert!(matches!(
            rpc(&json!({"method": "session/update", "params": {}})),
            Rpc::Notification {
                method: "session/update"
            }
        ));
        match rpc(&json!({"id": 7, "error": {"message": "boom"}})) {
            Rpc::Response { id, result } => {
                assert_eq!(id, 7);
                assert_eq!(result, Err("boom".to_owned()));
            }
            _ => panic!("an error record is a failed response"),
        }
        match rpc(&json!({"id": 8, "result": {"ok": true}})) {
            Rpc::Response { id, result } => {
                assert_eq!(id, 8);
                assert_eq!(result, Ok(json!({"ok": true})));
            }
            _ => panic!("a result record is a response"),
        }
        for ignored in [
            json!({"id": "not-an-integer", "result": {}}),
            json!({"id": null, "result": {}}),
            json!({}),
        ] {
            assert!(matches!(rpc(&ignored), Rpc::Ignored), "{ignored}");
        }
    }

    #[test]
    fn recovered_ids_stay_in_range_for_extreme_observed_bases() {
        for observed in [i64::MIN, -1, 0, 12, 1 << 52, i64::MAX] {
            let next = recovered_id_base(observed);
            assert!(next > 0, "{observed} -> {next}");
            assert!(next < 1 << 53, "{observed} -> {next}");
            assert!(next > observed.clamp(0, 1 << 52));
        }
    }

    #[test]
    fn rpc_request_does_not_panic_when_the_id_space_is_exhausted() {
        let mut next = i64::MAX;
        let (id, bytes) = rpc_request(&mut next, "session/prompt", json!({}));
        assert_eq!(id, i64::MAX);
        assert_eq!(next, i64::MAX);
        let line = std::str::from_utf8(&bytes).expect("utf-8 frame");
        assert!(line.ends_with('\n'));
        let value: Value = serde_json::from_str(line.trim_end()).expect("json");
        assert_eq!(value["id"], json!(id));
    }

    #[test]
    fn duplicate_acp_handshake_results_do_not_desynchronize_the_session() {
        let mut replay = RecoveryCodec::new(HarnessKind::Acp, Path::new("."), None, None);
        let init = json!({"id":1,"result":{"protocolVersion":1}});
        let session = json!({"id":2,"result":{"sessionId":"s"}});
        replay.decode(&init);
        replay.decode(&init);
        replay.decode(&session);
        replay.decode(&session);
        replay.decode(&init);
        let mut live = replay.into_codec().expect("one session");
        assert!(live.encode(1, &Command::Prompt("next".into())).is_some());
    }

    #[test]
    fn records_before_the_model_ack_do_not_consume_the_model_gate() {
        let mut replay =
            RecoveryCodec::new(HarnessKind::Acp, Path::new("."), Some("model"), Some(7));
        replay.decode(&json!({"id":1,"result":{"protocolVersion":1}}));
        replay.decode(&json!({"id":2,"result":{"sessionId":"s"}}));
        let early = replay.decode(&json!({"method":"session/update","params":{
            "sessionId":"s",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"early"}}
        }}));
        assert!(early.is_empty(), "the prompt is not open before set_model");
        assert!(replay
            .decode(&json!({"id":99,"result":{"stopReason":"end_turn"}}))
            .is_empty());
        replay.decode(&json!({"id":3,"result":{}}));
        let mut live = replay.into_codec().expect("model confirmed");
        let finished = live.decode_value(&json!({"id":4,"result":{"stopReason":"end_turn"}}));
        assert!(finished
            .events
            .iter()
            .any(|event| matches!(event, Native::Response { op: 7, .. })));
        assert_eq!(
            finished.events.last(),
            Some(&Native::Settled { interrupted: false })
        );
    }

    #[test]
    fn round_note_is_emitted_only_with_a_text_or_usage_observation() {
        assert!(round_note(None, None).is_none());
        assert!(matches!(
            round_note(Some("done".to_owned()), None),
            Some(Native::Note {
                text: Some(_),
                usage: None
            })
        ));
        assert!(matches!(
            round_note(None, Some(Usage::default())),
            Some(Native::Note {
                text: None,
                usage: Some(_)
            })
        ));
        assert!(matches!(
            round_note(Some("done".to_owned()), Some(Usage::default())),
            Some(Native::Note {
                text: Some(_),
                usage: Some(_)
            })
        ));
    }
}
