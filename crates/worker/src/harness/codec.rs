//! Per-Harness native framing: encode protocol-neutral [`Command`]s and decode stdout
//! records into [`Native`] observations. Provider details stay inside these modules.

use serde_json::Value;

use super::state::{Command, Native, Op};
use super::{acp, claude, codex, pi};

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
        let Ok(Value::Object(object)) = serde_json::from_slice::<Value>(record) else {
            return Decoded::default();
        };
        let value = Value::Object(object);
        match self {
            Self::Pi(codec) => codec.decode(&value),
            Self::Claude(codec) => codec.decode(&value),
            Self::Codex(codec) => codec.decode(&value),
            Self::Acp(codec) => codec.decode(&value),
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
    let id = record.get("id").filter(|id| !id.is_null());
    match (text(record, "method"), id) {
        (Some(method), Some(id)) => Rpc::Request { method, id },
        (Some(method), None) => Rpc::Notification { method },
        (None, Some(id)) => {
            let result = match record.get("error") {
                Some(error) => Err(text(error, "message").unwrap_or("error").to_owned()),
                None => Ok(record.get("result").cloned().unwrap_or(Value::Null)),
            };
            match id.as_i64() {
                Some(id) => Rpc::Response { id, result },
                None => Rpc::Ignored,
            }
        }
        (None, None) => Rpc::Ignored,
    }
}

/// Frame one JSON-RPC 2.0 request, advancing the codec's monotone request id.
pub(super) fn rpc_request(next_id: &mut i64, method: &str, params: Value) -> (i64, Vec<u8>) {
    *next_id += 1;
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
