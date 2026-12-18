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
    /// JSON-RPC responses to requests no [`Op`] owns (the Codex handshake).
    pub rpc: Vec<(i64, Result<Value, String>)>,
}

#[derive(Debug)]
pub enum Codec {
    Pi(pi::codec::Codec),
    Claude(claude::codec::Codec),
    Codex(codex::codec::Codec),
    Acp(acp::codec::Codec),
}

impl Codec {
    /// Frame `command`; `None` when the Harness has no active turn to address.
    pub fn encode(&mut self, op: Op, command: &Command) -> Option<Vec<u8>> {
        match self {
            Self::Pi(codec) => Some(codec.encode(op, command)),
            Self::Claude(codec) => codec.encode(op, command),
            Self::Codex(codec) => codec.encode(op, command),
            Self::Acp(codec) => codec.encode(op, command),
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

/// A string field of a JSON object, shared with the Activity parsers.
pub(crate) use crate::activity::value_field as text;
