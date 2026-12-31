//! Replay-aware native codec wrappers and the compact boundary checkpoint persisted for
//! restart recovery.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{rpc, Codec, Decoded, Rpc};
use crate::harness::state::{Native, Op};
use crate::harness::{acp, claude, codex, pi, HarnessKind};

/// Compact native codec state persisted with a Round boundary in `task.json`.
///
/// Recovery starts at `offset` instead of decoding every historical stdout record. The
/// checkpoint omits live-only command correlations, which are intentionally lost on restart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecoveryCheckpoint {
    offset: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    capabilities: Option<Capabilities>,
    codec: CodecCheckpoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Capabilities {
    steer: bool,
    interrupt: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "harness", content = "state", rename_all = "camelCase")]
enum CodecCheckpoint {
    Pi(pi::codec::RecoveryState),
    Claude(claude::codec::RecoveryState),
    Codex(codex::codec::RecoveryState),
    Acp(acp::codec::RecoveryState),
}

impl RecoveryCheckpoint {
    pub(crate) fn capture(offset: u64, capabilities: Option<(bool, bool)>, codec: &Codec) -> Self {
        let codec = match codec {
            Codec::Pi(codec) => CodecCheckpoint::Pi(codec.recovery_state()),
            Codec::Claude(codec) => CodecCheckpoint::Claude(codec.recovery_state()),
            Codec::Codex(codec) => CodecCheckpoint::Codex(codec.recovery_state()),
            Codec::Acp(codec) => CodecCheckpoint::Acp(codec.recovery_state()),
        };
        Self {
            offset,
            capabilities: capabilities.map(|(steer, interrupt)| Capabilities { steer, interrupt }),
            codec,
        }
    }

    pub(crate) fn offset(&self) -> u64 {
        self.offset
    }

    pub(crate) fn kind(&self) -> HarnessKind {
        match self.codec {
            CodecCheckpoint::Pi(_) => HarnessKind::Pi,
            CodecCheckpoint::Claude(_) => HarnessKind::Claude,
            CodecCheckpoint::Codex(_) => HarnessKind::Codex,
            CodecCheckpoint::Acp(_) => HarnessKind::Acp,
        }
    }

    pub(crate) fn capabilities(&self) -> Option<(bool, bool)> {
        self.capabilities.map(|caps| (caps.steer, caps.interrupt))
    }

    pub(crate) fn into_recovery(self) -> RecoveryCodec {
        let codec = match self.codec {
            CodecCheckpoint::Pi(state) => Codec::Pi(pi::codec::Codec::from_recovery(state)),
            CodecCheckpoint::Claude(state) => {
                Codec::Claude(claude::codec::Codec::from_recovery(state))
            }
            CodecCheckpoint::Codex(state) => {
                Codec::Codex(codex::codec::Codec::from_recovery(state))
            }
            CodecCheckpoint::Acp(state) => Codec::Acp(acp::codec::Codec::from_recovery(state)),
        };
        let handshake = match &codec {
            Codec::Codex(_) => RecoveryHandshake::Codex {
                init_request: None,
                thread_request: 0,
                opened: true,
            },
            Codec::Acp(_) => RecoveryHandshake::Acp {
                init_request: 0,
                startup: None,
                session_request: None,
                model_request: None,
                cwd: PathBuf::new(),
                model: None,
                opened: true,
            },
            Codec::Pi(_) | Codec::Claude(_) => RecoveryHandshake::None,
        };
        RecoveryCodec { codec, handshake }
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

    /// Rebuild queued input only within the unsettled tail. There is no old caller to ACK.
    pub fn decode_tail(&mut self, record: &Value, next_op: &mut Op) -> Vec<Native> {
        if let Codec::Claude(codec) = &mut self.codec {
            if let Some(event) = codec.recover_queued(record, next_op) {
                return vec![event];
            }
        }
        self.decode(record)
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

    pub fn begin_round(&mut self, open: bool) {
        match &mut self.codec {
            Codec::Codex(codec) => codec.begin_round(),
            // An opening checkpoint can still carry the preceding load flag.
            Codec::Acp(codec) if open => codec.prompt_started(),
            _ => {}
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
