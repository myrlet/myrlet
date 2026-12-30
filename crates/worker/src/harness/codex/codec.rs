//! Codex App Server (`codex app-server`, stdio JSON-RPC 2.0). Method and field names are
//! the 0.172.0 generated schema's: `initialize`/`initialized`, `thread/start`,
//! `turn/start`, `turn/interrupt`, and the `turn/started`/`turn/completed` notifications.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::harness::codec::{line, rpc, rpc_error, rpc_request, rpc_result, text, Decoded, Rpc};
use crate::harness::state::{is_recent_steer_correlation, Command, Native, NativeReply, Op};

mod children;
mod turns;

/// The unrestricted launch policy: the thread equivalent of
/// `--dangerously-bypass-approvals-and-sandbox`.
const APPROVAL_POLICY: &str = "never";
const SANDBOX: &str = "danger-full-access";
/// Settled turn ids remembered to fence duplicate notifications. Turn ids are opaque and only
/// compared, so a small bounded window is enough. Delayed *responses* are fenced by a lifetime
/// monotone request sequence instead, so no window size can resurrect a settled turn.
const SETTLED_TURNS: usize = 32;
/// Fixed budget for distinct managed child thread IDs retained for one execution.
const MAX_MANAGED_CHILDREN: usize = 64;
/// Maximum UTF-8 bytes in one managed child thread ID.
const MAX_CHILD_ID_BYTES: usize = 128;

fn valid_child_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_CHILD_ID_BYTES
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn bounded_child_ids(ids: BTreeSet<String>) -> (HashSet<String>, bool) {
    let mut bounded = HashSet::new();
    let mut overflowed = false;
    for id in ids {
        if !valid_child_id(&id) {
            overflowed = true;
            continue;
        }
        if bounded.len() >= MAX_MANAGED_CHILDREN {
            overflowed = true;
            break;
        }
        bounded.insert(id);
    }
    (bounded, overflowed)
}

#[derive(Debug, Default)]
pub struct Codec {
    next_id: i64,
    pending: HashMap<i64, Pending>,
    thread_id: Option<String>,
    turn_id: Option<String>,
    /// Lifetime monotone sequence of this execution's `turn/start` requests.
    next_turn_seq: u64,
    /// The sequence of the request that established the active turn.
    adopted_seq: Option<u64>,
    /// The highest request sequence whose turn has already settled.
    last_settled_seq: u64,
    /// Native turns that already settled, newest last. A repeated lifecycle notification must
    /// never make one active again.
    settled: VecDeque<String>,
    /// Client message IDs of accepted steers awaiting their user-message item.
    steer_ids: HashMap<String, Op>,
    /// Child threads with an explicit parent relationship to this execution.
    managed_children: HashSet<String>,
    /// Managed child threads that still have unmatched work for the current Round's
    /// settlement gate. An outbound `Prompt` (startup or idle Append) starts a new Round and
    /// clears this set; another native parent turn inside the same open Round leaves it
    /// intact. Identities remain known in `managed_children`/`terminal_children` across Rounds.
    pending_children: HashSet<String>,
    /// Managed child threads observed terminal; terminal state is monotonic.
    terminal_children: HashSet<String>,
    /// An over-budget or oversized new child was refused for the current Round. The Round
    /// stays gated until a new Round or explicit settlement path clears it.
    children_overflowed: bool,
}

/// The expected result shape belongs to the request. Only a prompt may establish
/// a new native turn, fenced by its monotone request sequence.
#[derive(Debug, Clone, Copy)]
enum Pending {
    Start { op: Op, seq: u64 },
    Steer(Op),
    Interrupt(Op),
}

/// History-derived Codex protocol state persisted at a Round boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::harness) struct RecoveryState {
    next_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    turn_id: Option<String>,
    next_turn_seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    adopted_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "is_zero")]
    last_settled_seq: u64,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    settled: VecDeque<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    managed_children: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pending_children: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    terminal_children: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    children_overflowed: bool,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl Codec {
    pub(in crate::harness) fn recovery_state(&self) -> RecoveryState {
        let unobserved_starts: Vec<u64> = self
            .pending
            .values()
            .filter_map(|pending| match pending {
                Pending::Start { seq, .. } => Some(*seq),
                Pending::Steer(_) | Pending::Interrupt(_) => None,
            })
            .collect();
        let history_seq = |seq: u64| {
            seq.saturating_sub(
                unobserved_starts
                    .iter()
                    .filter(|start| **start <= seq)
                    .count() as u64,
            )
        };
        RecoveryState {
            next_id: self.next_id,
            thread_id: self.thread_id.clone(),
            turn_id: self.turn_id.clone(),
            next_turn_seq: history_seq(self.next_turn_seq),
            adopted_seq: self.adopted_seq.map(history_seq),
            last_settled_seq: history_seq(self.last_settled_seq),
            settled: self.settled.clone(),
            managed_children: self.managed_children.iter().cloned().collect(),
            pending_children: self.pending_children.iter().cloned().collect(),
            terminal_children: self.terminal_children.iter().cloned().collect(),
            children_overflowed: self.children_overflowed,
        }
    }

    pub(in crate::harness) fn from_recovery(state: RecoveryState) -> Self {
        let (managed_children, managed_overflow) = bounded_child_ids(state.managed_children);
        let (pending, pending_overflow) = bounded_child_ids(state.pending_children);
        let pending_children: HashSet<String> = pending
            .into_iter()
            .filter(|id| managed_children.contains(id))
            .collect();
        let terminal_children: HashSet<String> = state
            .terminal_children
            .into_iter()
            .filter(|id| {
                valid_child_id(id)
                    && managed_children.contains(id)
                    && !pending_children.contains(id)
            })
            .collect();
        Self {
            next_id: state.next_id,
            thread_id: state.thread_id,
            turn_id: state.turn_id,
            next_turn_seq: state.next_turn_seq,
            adopted_seq: state.adopted_seq,
            last_settled_seq: state.last_settled_seq,
            settled: state.settled,
            managed_children,
            pending_children,
            terminal_children,
            children_overflowed: state.children_overflowed || managed_overflow || pending_overflow,
            ..Self::default()
        }
    }

    /// A JSON-RPC request not owned by an [`Op`]; its answer arrives in [`Decoded::rpc`].
    pub fn request(&mut self, method: &str, params: Value) -> (i64, Vec<u8>) {
        rpc_request(&mut self.next_id, method, params)
    }

    pub fn notification(method: &str) -> Vec<u8> {
        line(&json!({"jsonrpc": "2.0", "method": method}))
    }

    pub fn initialize_params() -> Value {
        json!({"clientInfo": {"name": "myrlet", "version": env!("CARGO_PKG_VERSION")}})
    }

    /// `thread/start` in the Task directory.
    pub fn open_params(cwd: &Path, model: Option<&str>) -> (&'static str, Value) {
        let mut params = json!({
            "cwd": cwd.display().to_string(),
            "approvalPolicy": APPROVAL_POLICY,
            "sandbox": SANDBOX,
        });
        if let Some(model) = model {
            params["model"] = json!(model);
        }
        ("thread/start", params)
    }

    /// Bind the opened thread from the `thread/start` result.
    pub fn opened(&mut self, result: &Value) -> Option<&str> {
        let id = text(result.get("thread")?, "id").filter(|id| !id.trim().is_empty())?;
        self.thread_id = Some(id.to_owned());
        self.thread_id.as_deref()
    }

    pub fn resume_requests(&mut self) {
        self.next_id = crate::harness::codec::recovered_id_base(self.next_id);
    }

    /// Replaying a new Round crosses the same child boundary as writing its prompt.
    pub fn begin_round(&mut self) {
        self.pending_children.clear();
        self.children_overflowed = false;
    }

    /// Reconstruct a turn start from a replayed `turn/start` response whose original request
    /// correlation was lost with the previous Worker process. Returns whether this response
    /// established a new active turn for the machine replay.
    pub fn replay_turn_response(&mut self, id: i64, result: Result<Value, String>) -> bool {
        // Failed replies and non-turn responses consume request IDs too.
        self.next_id = self.next_id.max(id);
        let Some(turn) = result.as_ref().ok().and_then(start_turn_id) else {
            return false;
        };
        let seq = self
            .next_turn_seq
            .max(self.last_settled_seq)
            .saturating_add(1);
        if self.adopt(turn, seq) {
            self.next_turn_seq = seq;
            true
        } else {
            false
        }
    }

    pub fn encode(&mut self, op: Op, command: &Command) -> Option<Vec<u8>> {
        let thread = self.thread_id.clone()?;
        let (method, params, pending) = match command {
            Command::Prompt(message) => {
                self.next_turn_seq += 1;
                let seq = self.next_turn_seq;
                // Startup and idle Append are the only Worker-driven Round boundaries.
                // Child membership is scoped to the Round that owned the work: a child still
                // alive from an already-settled Round (for example after an Interrupt) must
                // not keep the new Round waiting unless fresh collaboration evidence
                // explicitly re-associates it. A parent turn started by the Harness inside
                // the same open Round must retain the current Round's pending children.
                self.begin_round();
                (
                    "turn/start",
                    json!({"threadId": thread, "input": input(message)}),
                    Pending::Start { op, seq },
                )
            }
            Command::Interrupt => {
                let turn = self.turn_id.as_deref()?;
                (
                    "turn/interrupt",
                    json!({"threadId": thread, "turnId": turn}),
                    Pending::Interrupt(op),
                )
            }
            Command::Steer(message) => {
                let turn = self.turn_id.as_deref()?;
                let client_id = format!("myrlet-steer-{op}");
                self.steer_ids.insert(client_id.clone(), op);
                (
                    "turn/steer",
                    json!({
                        "threadId": thread,
                        "expectedTurnId": turn,
                        "clientUserMessageId": client_id,
                        "input": input(message),
                    }),
                    Pending::Steer(op),
                )
            }
            Command::ClearQueue => return None,
        };
        let (id, bytes) = self.request(method, params);
        self.pending.insert(id, pending);
        self.prune_steer_correlations(op);
        Some(bytes)
    }

    pub(in crate::harness) fn round_settled(&mut self) {
        self.steer_ids.clear();
        self.pending
            .retain(|_, pending| !matches!(pending, Pending::Steer(_)));
    }

    fn prune_steer_correlations(&mut self, newest: Op) {
        self.steer_ids
            .retain(|_, op| is_recent_steer_correlation(*op, newest));
        self.pending.retain(|_, pending| match pending {
            Pending::Steer(op) => is_recent_steer_correlation(*op, newest),
            _ => true,
        });
    }

    pub fn decode(&mut self, record: &Value) -> Decoded {
        let mut decoded = Decoded::default();
        match rpc(record) {
            Rpc::Request { method, id } => decoded.replies.push(decline(method, id)),
            Rpc::Notification { method } => {
                self.notification_event(method, record, &mut decoded);
            }
            Rpc::Response { id, result } => {
                let Some(pending) = self.pending.get(&id).copied() else {
                    decoded
                        .rpc
                        .push((id, result.cloned().map_err(str::to_owned)));
                    return decoded;
                };
                // Validate before removing the correlation. A malformed success is
                // neither an ACK nor a refusal; the real reply can still arrive.
                let mut started = false;
                let op = match (pending, result) {
                    (Pending::Start { op, seq }, Ok(value)) => {
                        let Some(turn) = start_turn_id(value) else {
                            return decoded;
                        };
                        started = self.adopt(turn, seq);
                        op
                    }
                    (Pending::Steer(_), Ok(value))
                        if text(value, "turnId").is_none_or(|id| id.trim().is_empty()) =>
                    {
                        return decoded;
                    }
                    (Pending::Interrupt(_), Ok(value)) if !value.is_object() => return decoded,
                    (
                        Pending::Start { op, .. } | Pending::Steer(op) | Pending::Interrupt(op),
                        _,
                    ) => op,
                };
                self.pending.remove(&id);
                // Reconcile the original prompt before delivering any new start evidence.
                decoded.events.push(Native::Response {
                    op,
                    result: result
                        .map(|_| NativeReply::default())
                        .map_err(str::to_owned),
                });
                if started {
                    decoded.events.push(Native::TurnStarted);
                }
            }
            Rpc::Ignored => {}
        }
        decoded
    }
}

fn input(message: &str) -> Value {
    json!([{"type": "text", "text": message}])
}

// Live and replayed starts must agree on ownership. A blank id must not
// occupy the active turn and fence out its real start or completion.
fn start_turn_id(value: &Value) -> Option<&str> {
    turn_id(value).filter(|id| !id.trim().is_empty())
}

fn turn_id(value: &Value) -> Option<&str> {
    text(value.get("turn")?, "id")
}

/// Answer a server-initiated request the Worker cannot honour: decline approvals and
/// elicitations, and refuse everything else (including user input) with an error.
fn decline(method: &str, id: &Value) -> Vec<u8> {
    let result = match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            json!({"decision": "decline"})
        }
        "execCommandApproval" | "applyPatchApproval" => json!({"decision": "denied"}),
        "mcpServer/elicitation/request" => json!({"action": "decline"}),
        _ => return rpc_error(id),
    };
    rpc_result(id, result)
}

#[cfg(test)]
mod tests;
