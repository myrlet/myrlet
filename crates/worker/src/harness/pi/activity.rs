//! Pi `--mode rpc` events.
//!
//! The RPC mode emits the same agent event stream as JSON mode plus protocol records. Session,
//! agent and turn boundaries become `lifecycle` items. Assistant text, thinking and tool-call
//! blocks are folded from `message_start`/`message_update`/`message_end` (including the native
//! `assistantMessageEvent` stream deltas); a final snapshot supersedes accumulated deltas and
//! only one row per logical block is kept. `tool_execution_start/update/end` correlate by
//! `toolCallId` and reconcile the assistant message's tool block, so the same invocation never
//! becomes two rows. Turn/agent snapshots are read for reconciliation only and never append the
//! same history twice.
//!
//! RPC-only records are protocol, not Activity: `response` (a reply to a Worker command),
//! `queue_update` and `extension_ui_request` produce no timeline item and are not counted as
//! `unknown`. A `get_state` response may still supply the session id and model as run facts.
//! The first genuine user-input message is the echoed startup prompt, which the architecture
//! excludes from Activity; later user messages are projected once as `user`.
//!
//! Usage is Round Result data reported by the native codec, never Activity. Pi's own
//! cumulative session stats are not consulted.

use std::collections::HashMap;

use serde_json::{Map, Value};

use protocol as p;

use crate::activity::{
    lifecycle_event, record_unknown, string_field, ActivityEvent, RecentKeys, RunEndOutcome,
    RunFacts,
};

mod messages;
mod tools;

/// RPC records that are protocol control rather than Harness Activity.
const CONTROL_TYPES: &[&str] = &["response", "queue_update", "extension_ui_request"];

pub struct PiParser {
    message: Option<MessageState>,
    tools: HashMap<String, ToolState>,
    /// Recently completed tool keys, so a later snapshot, late progress, duplicate start or
    /// duplicate completion cannot reopen, overwrite or downgrade a terminal row; active tools
    /// stay pinned in `tools` outside this window.
    completed_tools: RecentKeys,
    unknown: HashMap<String, u64>,
    turn_index: u64,
    message_index: u64,
    /// Genuine user-input messages seen, to exclude the echoed startup prompt.
    user_messages: u64,
    session_started: bool,
    /// The current turn's final assistant `stopReason`, classified as terminal evidence.
    /// Reset when a new turn or agent run starts, so a later turn never inherits it.
    final_stop: Option<FinalStop>,
    /// A low-level agent run is open (`agent_start` seen, `agent_settled` not yet).
    agent_open: bool,
}

/// A recognized terminal assistant `stopReason` observed in the current turn.
///
/// `agent_settled` only reports how the run ended; it never proves the final turn reached
/// its own terminal state. Intermediate values (`toolUse`, `pending`) and anything
/// unrecognized stay inconclusive, so the run reports no outcome instead of completing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FinalStop {
    Completed,
    Failed,
    Interrupted,
}

impl FinalStop {
    fn classify(stop_reason: &str) -> Option<Self> {
        match stop_reason {
            "stop" => Some(Self::Completed),
            "error" => Some(Self::Failed),
            "aborted" => Some(Self::Interrupted),
            _ => None,
        }
    }

    fn outcome(self) -> RunEndOutcome {
        match self {
            Self::Completed => RunEndOutcome::Completed,
            Self::Failed => RunEndOutcome::Failed,
            Self::Interrupted => RunEndOutcome::Interrupted,
        }
    }
}

impl PiParser {
    pub(crate) fn new() -> Self {
        Self {
            message: None,
            tools: HashMap::new(),
            completed_tools: RecentKeys::default(),
            unknown: HashMap::new(),
            turn_index: 0,
            message_index: 0,
            user_messages: 0,
            session_started: false,
            final_stop: None,
            agent_open: false,
        }
    }
}

struct MessageState {
    key: String,
    role: p::MessageRole,
    /// A tool-result message is not a genuine message; it only reconciles its tool.
    tool_result: bool,
    /// The echoed startup prompt is not an Activity item.
    suppressed: bool,
    blocks: Vec<BlockState>,
    /// The message's native timestamp, retained for block updates and tool calls.
    timestamp_ms: Option<i64>,
}

enum BlockState {
    Text {
        text: String,
        /// Native `text_end` or the final message snapshot has closed this block.
        completed: bool,
    },
    Thinking {
        display: Option<String>,
        duration_ms: Option<u64>,
        /// Native final block or the final message snapshot has closed this block.
        completed: bool,
    },
    ToolCall,
    Other,
}

#[derive(Clone)]
struct ToolState {
    name: String,
    input: Option<Value>,
    progress: Option<String>,
    /// Native start time retained across tool execution updates and completion.
    timestamp_ms: Option<i64>,
    /// Native start-event time used only for a missing-duration fallback.
    started_ms: Option<i64>,
}

impl PiParser {
    pub(crate) fn push(
        &mut self,
        value: &Value,
        facts: &mut RunFacts,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some(obj) = value.as_object() else {
            return;
        };
        let timestamp = Self::event_timestamp_ms(obj);
        let before = out.len();
        match string_field(obj, "type") {
            Some("session") => {
                if let Some(id) = string_field(obj, "id") {
                    facts.session_id = Some(id.to_owned());
                }
                self.start_session(out);
            }
            Some("response") => {
                self.control_response(obj, facts, out);
            }
            Some("agent_start") => {
                // A new run voids the previous run's outcome and terminal evidence; only its
                // own settlement (or final message) makes the outcome conclusive again.
                self.agent_open = true;
                self.final_stop = None;
                facts.end_outcome = None;
                out.push(lifecycle_event(
                    p::LifecycleScope::Agent,
                    p::LifecyclePhase::Start,
                ))
            }
            Some("agent_end") => {
                self.reconcile_snapshot(obj, out);
                out.push(lifecycle_event(
                    p::LifecycleScope::Agent,
                    p::LifecyclePhase::End,
                ));
            }
            Some("agent_settled") => {
                self.agent_open = false;
                let aborted = obj.get("aborted").and_then(Value::as_bool);
                // Only a recognized terminal assistant `stopReason` from this turn, plus this
                // settlement record, proves how the final turn ended. An explicit `aborted`
                // (or a native `stopReason: "aborted"`) is an interruption even without other
                // evidence; otherwise an inconclusive final turn reports absent, never
                // Completed.
                facts.end_outcome = if aborted == Some(true) {
                    Some(RunEndOutcome::Interrupted)
                } else {
                    self.final_stop.map(FinalStop::outcome)
                };
                let mut event =
                    lifecycle_event(p::LifecycleScope::Agent, p::LifecyclePhase::Settled);
                if let p::ActivityData::Lifecycle(data) = &mut event.data {
                    data.aborted = aborted;
                }
                out.push(event);
            }
            Some("turn_start") => {
                self.turn_index += 1;
                self.message = None;
                // A new turn supersedes any earlier outcome and terminal evidence until this
                // turn's own terminal `stopReason` and the run's settlement arrive.
                self.final_stop = None;
                facts.end_outcome = None;
                out.push(lifecycle_event(
                    p::LifecycleScope::Turn,
                    p::LifecyclePhase::Start,
                ));
            }
            Some("turn_end") => {
                self.reconcile_snapshot(obj, out);
                let mut event = lifecycle_event(p::LifecycleScope::Turn, p::LifecyclePhase::End);
                // Pi's terminal evidence for the turn lives on its final assistant message,
                // not on `turn_end`. Project that canonical outcome onto the boundary so
                // failed and interrupted Turn Ends survive the plain-step filter while
                // normal/tool-use intermediate steps remain filtered.
                if let p::ActivityData::Lifecycle(data) = &mut event.data {
                    match self.final_stop {
                        Some(FinalStop::Completed) => {
                            data.stop_reason = Some("completed".to_owned());
                        }
                        Some(FinalStop::Failed) => {
                            data.stop_reason = Some("failed".to_owned());
                        }
                        Some(FinalStop::Interrupted) => {
                            data.stop_reason = Some("interrupted".to_owned());
                            data.aborted = Some(true);
                        }
                        None => {}
                    }
                }
                out.push(event);
            }
            Some("message_start") => self.start_message(obj),
            Some("message_update") => self.update_message(obj, out),
            Some("message_end") => self.end_message(obj, facts, out),
            Some("tool_execution_start") => self.tool_start(obj, out),
            Some("tool_execution_update") => self.tool_update(obj, out),
            Some("tool_execution_end") => self.tool_end(obj, out),
            Some(kind) if CONTROL_TYPES.contains(&kind) => {}
            Some(other) => self.unknown_type(other, string_field(obj, "subtype"), out),
            None => {}
        }
        for event in &mut out[before..] {
            if event.timestamp_ms.is_none() {
                event.timestamp_ms = timestamp;
            }
        }
    }

    /// A native top-level timestamp from a Pi RPC record, when present.
    pub(super) fn native_timestamp_ms(obj: &Map<String, Value>) -> Option<i64> {
        ["timestamp", "timestampMs", "startedAtMs"]
            .iter()
            .find_map(|key| crate::activity::time::field_ms(obj, key))
    }

    /// The native source time of a Pi record, including the nested message timestamps that
    /// `turn_end` and `agent_end` snapshots carry for their lifecycle boundaries.
    fn event_timestamp_ms(obj: &Map<String, Value>) -> Option<i64> {
        Self::native_timestamp_ms(obj)
            .or_else(|| {
                obj.get("message")
                    .and_then(Value::as_object)
                    .and_then(Self::native_timestamp_ms)
            })
            .or_else(|| {
                obj.get("messages")
                    .and_then(Value::as_array)
                    .and_then(|messages| {
                        messages
                            .iter()
                            .rev()
                            .filter_map(Value::as_object)
                            .find_map(Self::native_timestamp_ms)
                    })
            })
    }

    fn start_session(&mut self, out: &mut Vec<ActivityEvent>) {
        if !self.session_started {
            self.session_started = true;
            out.push(lifecycle_event(
                p::LifecycleScope::Session,
                p::LifecyclePhase::Start,
            ));
        }
    }

    /// A `get_state` reply carries the actual session id and model; every other reply is only
    /// addressed by its command and produces no Activity.
    fn control_response(
        &mut self,
        obj: &Map<String, Value>,
        facts: &mut RunFacts,
        out: &mut Vec<ActivityEvent>,
    ) {
        if string_field(obj, "command") != Some("get_state") {
            return;
        }
        let Some(data) = obj.get("data").and_then(Value::as_object) else {
            return;
        };
        if let Some(session) = string_field(data, "sessionId") {
            facts.session_id = Some(session.to_owned());
            // The adapter queries `get_state` before the first prompt, so this opens the
            // session before any turn.
            self.start_session(out);
        }
        if let Some(model) = data
            .get("model")
            .and_then(Value::as_object)
            .and_then(|model| string_field(model, "id"))
        {
            facts.model = Some(model.to_owned());
        }
    }

    fn unknown_type(&mut self, kind: &str, subtype: Option<&str>, out: &mut Vec<ActivityEvent>) {
        let key = format!("pi-unk-type:{kind}:{}", subtype.unwrap_or("-"));
        out.push(record_unknown(&mut self.unknown, key, kind, subtype));
    }

    /// A low-level agent run still open at handling end proves no terminal behavior, so any
    /// earlier outcome must not stand.
    pub(crate) fn finish(&mut self, facts: &mut RunFacts) {
        if self.agent_open {
            facts.end_outcome = None;
        }
    }
}
