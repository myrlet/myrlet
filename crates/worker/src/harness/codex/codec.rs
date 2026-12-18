//! Codex App Server (`codex app-server`, stdio JSON-RPC 2.0). Method and field names are
//! the 0.172.0 generated schema's: `initialize`/`initialized`, `thread/start`,
//! `turn/start`, `turn/interrupt`, and the `turn/started`/`turn/completed` notifications.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

use serde_json::{json, Map, Value};

use crate::harness::codec::{line, text, Decoded};
use crate::harness::state::{Command, Native, NativeReply, Op};

/// The unrestricted launch policy: the thread equivalent of
/// `--dangerously-bypass-approvals-and-sandbox`.
const APPROVAL_POLICY: &str = "never";
const SANDBOX: &str = "danger-full-access";
/// Settled turn ids remembered to fence duplicate notifications. Turn ids are opaque and only
/// compared, so a small bounded window is enough. Delayed *responses* are fenced by a lifetime
/// monotone request sequence instead, so no window size can resurrect a settled turn.
const SETTLED_TURNS: usize = 32;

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
}

/// One outstanding request: the [`Op`] it answers and its monotone turn sequence.
#[derive(Debug, Clone, Copy)]
struct Pending {
    op: Op,
    seq: u64,
}

impl Codec {
    /// A JSON-RPC request not owned by an [`Op`]; its answer arrives in [`Decoded::rpc`].
    pub fn request(&mut self, method: &str, params: Value) -> (i64, Vec<u8>) {
        self.next_id += 1;
        let id = self.next_id;
        let record = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        (id, line(&record))
    }

    pub fn notification(method: &str) -> Vec<u8> {
        line(&json!({"jsonrpc": "2.0", "method": method}))
    }

    pub fn initialize_params() -> Value {
        json!({"clientInfo": {"name": "myrlet", "version": env!("CARGO_PKG_VERSION")}})
    }

    /// `thread/start` in the Task directory.
    pub fn open_params(cwd: &Path, model: Option<&str>) -> (&'static str, Value) {
        let mut params = Map::new();
        params.insert("cwd".into(), json!(cwd.display().to_string()));
        params.insert("approvalPolicy".into(), json!(APPROVAL_POLICY));
        params.insert("sandbox".into(), json!(SANDBOX));
        if let Some(model) = model {
            params.insert("model".into(), json!(model));
        }
        ("thread/start", Value::Object(params))
    }

    /// Bind the opened thread from the `thread/start` result.
    pub fn opened(&mut self, result: &Value) -> Option<&str> {
        let id = result.get("thread").and_then(|thread| text(thread, "id"))?;
        self.thread_id = Some(id.to_owned());
        self.thread_id.as_deref()
    }

    pub fn encode(&mut self, op: Op, command: &Command) -> Option<Vec<u8>> {
        let thread = self.thread_id.clone()?;
        // Only a prompt starts a new native turn; it gets the next monotone sequence.
        // Interrupt addresses the active turn and carries the last adopted sequence.
        let (method, params, seq) = match command {
            Command::Prompt(message) => {
                self.next_turn_seq += 1;
                let seq = self.next_turn_seq;
                // Startup and idle Append are the only Worker-driven Round boundaries.
                // Child membership is scoped to the Round that owned the work: a child still
                // alive from an already-settled Round (for example after an Interrupt) must
                // not keep the new Round waiting unless fresh collaboration evidence
                // explicitly re-associates it. A parent turn started by the Harness inside
                // the same open Round must retain the current Round's pending children.
                self.pending_children.clear();
                (
                    "turn/start",
                    json!({"threadId": thread, "input": input(message)}),
                    seq,
                )
            }
            Command::Interrupt => {
                let turn = self.turn_id.clone()?;
                (
                    "turn/interrupt",
                    json!({"threadId": thread, "turnId": turn}),
                    self.adopted_seq.unwrap_or(0),
                )
            }
            Command::Steer(message) => {
                let turn = self.turn_id.clone()?;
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
                    self.adopted_seq.unwrap_or(0),
                )
            }
            Command::ClearQueue => return None,
        };
        let (id, bytes) = self.request(method, params);
        self.pending.insert(id, Pending { op, seq });
        Some(bytes)
    }

    pub fn decode(&mut self, record: &Value) -> Decoded {
        let mut decoded = Decoded::default();
        let id = record.get("id").filter(|id| !id.is_null());
        match (text(record, "method"), id) {
            (Some(method), Some(id)) => decoded.replies.push(decline(method, id)),
            (Some(method), None) => self.notification_event(method, record, &mut decoded),
            (None, Some(id)) => {
                let result = match record.get("error") {
                    Some(error) => Err(text(error, "message").unwrap_or("error").to_owned()),
                    None => Ok(record.get("result").cloned().unwrap_or(Value::Null)),
                };
                let Some(id) = id.as_i64() else {
                    return decoded;
                };
                match self.pending.remove(&id) {
                    Some(Pending { op, seq }) => {
                        // The correlated answer is always emitted so its own prompt is
                        // reconciled. Turn ownership then follows this response's turn id:
                        // a response may start that turn only if its request sequence is
                        // newer than the highest settled one and no newer turn owns control,
                        // so a delayed response can never resurrect a settled turn whatever
                        // its turn id's position in any bounded window.
                        let started = result.as_ref().ok().and_then(turn_id).map(str::to_owned);
                        decoded.events.push(Native::Response {
                            op,
                            result: result.map(|_| NativeReply::default()),
                        });
                        if let Some(turn) = started {
                            if self.adopt(&turn, seq) {
                                decoded.events.push(Native::TurnStarted);
                            }
                        }
                    }
                    None => decoded.rpc.push((id, result)),
                }
            }
            (None, None) => {}
        }
        decoded
    }

    /// Adopt `turn` as the active native turn, or refuse stale/duplicate evidence.
    ///
    /// A turn whose request sequence is not newer than the highest settled sequence can never
    /// become active again, however late its response arrives: the lifetime monotone sequence
    /// — not a bounded id window — fences delayed starts. A different turn already holding
    /// control is not displaced by a late record either.
    fn adopt(&mut self, turn: &str, seq: u64) -> bool {
        if seq <= self.last_settled_seq || self.is_settled(turn) {
            return false;
        }
        if self.turn_id.as_deref() == Some(turn) {
            return false;
        }
        if self.turn_id.is_some() {
            // A new turn can only start after the previous completion, which clears
            // `turn_id`; while one is active a different start is stale or replayed.
            return false;
        }
        self.turn_id = Some(turn.to_owned());
        self.adopted_seq = Some(seq);
        true
    }

    /// Whether `turn`'s completion is the current turn settling.
    ///
    /// A completion for the active turn settles it; with no active turn id (fresh execution
    /// or a turn already cleared) any not-yet-settled turn settles, preserving the legacy
    /// `turn_id.is_none()` case. An already-settled, superseded or foreign turn is stale.
    fn completes(&self, turn: &str) -> bool {
        if self.is_settled(turn) {
            return false;
        }
        match self.turn_id.as_deref() {
            Some(active) if active != turn => false,
            Some(_) => true,
            None => self
                .adopted_seq
                .is_none_or(|seq| seq > self.last_settled_seq),
        }
    }

    fn is_settled(&self, turn: &str) -> bool {
        self.settled.iter().any(|settled| settled == turn)
    }

    /// Whether a turn-scoped observation belongs to the active turn.
    ///
    /// A named turn must be the active one. A missing turn id cannot name an older turn, so
    /// while one turn is active it is attributed to that turn; with no active turn there is no
    /// safe owner and the observation stays ungrouped.
    fn is_active_turn(&self, params: &Value) -> bool {
        let turn = text(params, "turnId").or_else(|| turn_id(params));
        match turn {
            Some(turn) => self.turn_id.as_deref() == Some(turn),
            None => self.turn_id.is_some(),
        }
    }

    fn mark_settled(&mut self, turn: &str) {
        if self.is_settled(turn) {
            return;
        }
        // The settled turn's request sequence is the fence: any later response at or below it
        // belongs to an already-settled turn. A completion that preceded its own start response
        // has no adopted sequence, so fence every prompt already issued: the response either
        // belongs to this settled turn or an older one, and can never re-establish ownership.
        self.last_settled_seq = self
            .last_settled_seq
            .max(self.adopted_seq.unwrap_or(self.next_turn_seq));
        if self.settled.len() >= SETTLED_TURNS {
            self.settled.pop_front();
        }
        self.settled.push_back(turn.to_owned());
    }

    fn notification_event(&mut self, method: &str, record: &Value, decoded: &mut Decoded) {
        let params = record.get("params").unwrap_or(&Value::Null);
        // Only this execution's thread owns parent turn/result/usage state. Nested agents
        // run on other threads, so their records never produce parent Notes or settlement.
        let ours =
            self.thread_id.is_some() && text(params, "threadId") == self.thread_id.as_deref();
        if !ours {
            if matches!(method, "item/started" | "item/completed") {
                if let Some(active) = self.track_collab_item(params) {
                    decoded.events.push(Native::ChildAgentsChanged { active });
                }
            }
            if let Some(active) = self.track_child_notification(method, params) {
                decoded.events.push(Native::ChildAgentsChanged { active });
            }
            return;
        }
        if matches!(method, "item/started" | "item/completed") {
            if let Some(active) = self.track_collab_item(params) {
                decoded.events.push(Native::ChildAgentsChanged { active });
            }
            if let Some(client_id) = params.get("item").and_then(|item| text(item, "clientId")) {
                if let Some(op) = self.steer_ids.remove(client_id) {
                    decoded.events.push(Native::SteerConsumed { op });
                }
            }
        }
        match method {
            "item/completed" => {
                if self.is_active_turn(params) {
                    if let Some(text) = codex_agent_text(params) {
                        decoded.events.push(Native::Note {
                            text: Some(text),
                            usage: None,
                        });
                    }
                }
            }
            "thread/tokenUsage/updated" => {
                if self.is_active_turn(params) {
                    if let Some(usage) = codex_usage(params) {
                        decoded.events.push(Native::Note {
                            text: None,
                            usage: Some(usage),
                        });
                    }
                }
            }
            "turn/started" => {
                // A repeated start for the active turn is not new evidence, and a start for a
                // turn already settled (a late or replayed notification) must not revive it.
                // A notification carries no request sequence: it can only adopt the next
                // sequence, never an older one, so it can never outrank a fenced response.
                if let Some(turn) = turn_id(params) {
                    // A notification carries no request sequence; it advances the lifetime
                    // fence past anything already settled so it can only ever describe the
                    // next turn, never one that already settled.
                    let seq = self
                        .next_turn_seq
                        .max(self.last_settled_seq)
                        .saturating_add(1);
                    if self.adopt(turn, seq) {
                        self.next_turn_seq = seq;
                        decoded.events.push(Native::TurnStarted);
                    }
                }
            }
            "turn/completed" => {
                let completed = turn_id(params).map(str::to_owned);
                // Only the current turn's completion settles it; an already-settled,
                // superseded or unknown turn's completion is a stale record. A completion
                // that precedes the start evidence still settles, because the id is the one
                // the active turn will own.
                if completed
                    .as_deref()
                    .is_some_and(|turn| self.completes(turn))
                {
                    let interrupted = turn_status(params) == Some("interrupted");
                    if let Some(turn) = completed {
                        self.mark_settled(&turn);
                    }
                    self.turn_id = None;
                    self.adopted_seq = None;
                    self.steer_ids.clear();
                    decoded.events.push(Native::Settled { interrupted });
                } else if completed.is_none() && self.turn_id.is_none() {
                    // A completion without a turn id settles an execution whose turn was
                    // never identified (for example after a restart that lost the id).
                    decoded.events.push(Native::Settled {
                        interrupted: turn_status(params) == Some("interrupted"),
                    });
                }
            }
            _ => {}
        }
    }
}

impl Codec {
    /// Track explicit parent/child managed agent threads from collab tool-call items on
    /// this execution's own thread (or a managed descendant). Only their lifecycle gates
    /// settlement; messages and usage stay out of the main thread result. A child observed
    /// terminal is never revived by a stale running `agentsStates` observation.
    fn track_collab_item(&mut self, params: &Value) -> Option<usize> {
        let item = params.get("item")?;
        if text(item, "type") != Some("collabAgentToolCall") {
            return None;
        }
        let sender = text(item, "senderThreadId")?;
        let ours_or_descendant =
            self.thread_id.as_deref() == Some(sender) || self.managed_children.contains(sender);
        if !ours_or_descendant {
            return None;
        }
        let receivers = item.get("receiverThreadIds")?.as_array()?;
        let states = item.get("agentsStates");
        let fresh_resume = text(item, "tool") == Some("resumeAgent");
        let mut synced = false;
        for receiver in receivers.iter().filter_map(Value::as_str) {
            if self.thread_id.as_deref() == Some(receiver) {
                continue;
            }
            self.managed_children.insert(receiver.to_owned());
            if fresh_resume {
                // An explicit resume of the same child thread starts new activity; it is not
                // a stale running snapshot of the already-terminal child.
                self.terminal_children.remove(receiver);
            }
            let status = states
                .and_then(|states| states.get(receiver))
                .and_then(|state| text(state, "status"));
            let terminal = matches!(
                status,
                Some("completed" | "errored" | "interrupted" | "shutdown" | "notFound")
            );
            if terminal {
                self.terminal_children.insert(receiver.to_owned());
                self.pending_children.remove(receiver);
                synced = true;
            } else if !self.terminal_children.contains(receiver) {
                self.pending_children.insert(receiver.to_owned());
                synced = true;
            }
        }
        // Fresh collaboration evidence re-synchronizes the Machine's current-Round absolute
        // count even when the Round-scoped set already contains the same child (for example
        // sendInput re-associating a child carried across an Interrupt/Round boundary). A
        // stale running snapshot for a terminal child takes neither branch and emits nothing.
        synced.then_some(self.pending_children.len())
    }

    /// A managed child thread notification gates settlement without becoming main-thread
    /// turn/result/usage evidence. Terminal child state is monotonic.
    fn track_child_notification(&mut self, method: &str, params: &Value) -> Option<usize> {
        let thread = text(params, "threadId")?;
        if !self.managed_children.contains(thread) {
            return None;
        }
        let handled = match method {
            "turn/started" => {
                // A new native child turn is fresh activity on the managed child, including
                // a resumed thread; stale running snapshots are guarded in track_collab_item.
                self.terminal_children.remove(thread);
                self.pending_children.insert(thread.to_owned());
                true
            }
            "turn/completed" | "thread/closed" | "thread/deleted" => {
                self.terminal_children.insert(thread.to_owned());
                self.pending_children.remove(thread);
                true
            }
            "thread/status/changed" => {
                let status = params.get("status").and_then(|s| text(s, "type"));
                let terminal = matches!(status, Some("systemError" | "notLoaded"));
                if terminal {
                    self.terminal_children.insert(thread.to_owned());
                    self.pending_children.remove(thread);
                }
                terminal
            }
            _ => false,
        };
        // Fresh child lifecycle evidence always re-synchronizes the Machine's current-Round
        // absolute count even when the Round-scoped pending set cardinality is unchanged.
        handled.then_some(self.pending_children.len())
    }
}

fn input(message: &str) -> Value {
    json!([{"type": "text", "text": message}])
}

fn turn_id(value: &Value) -> Option<&str> {
    value.get("turn").and_then(|turn| text(turn, "id"))
}

/// The terminal status of a `turn/completed` notification's turn, e.g. `"interrupted"`.
fn turn_status(params: &Value) -> Option<&str> {
    params.get("turn").and_then(|turn| text(turn, "status"))
}

/// Answer a server-initiated request the Worker cannot honour: decline approvals and
/// elicitations, and refuse everything else (including user input) with an error.
fn decline(method: &str, id: &Value) -> Vec<u8> {
    let result = match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            Some(json!({"decision": "decline"}))
        }
        "execCommandApproval" | "applyPatchApproval" => Some(json!({"decision": "denied"})),
        "mcpServer/elicitation/request" => Some(json!({"action": "decline"})),
        _ => None,
    };
    let record = match result {
        Some(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        None => json!({"jsonrpc": "2.0", "id": id, "error": {
            "code": -32601,
            "message": "Myrlet does not answer this request",
        }}),
    };
    line(&record)
}

fn codex_agent_text(params: &Value) -> Option<String> {
    let item = params.get("item")?.as_object()?;
    if item.get("type").and_then(Value::as_str) != Some("agentMessage") {
        return None;
    }
    item.get("text")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
}

fn codex_usage(params: &Value) -> Option<protocol::Usage> {
    let last = params.get("tokenUsage")?.get("last")?.as_object()?;
    let cached = json_u64(last, "cachedInputTokens");
    let input =
        json_u64(last, "inputTokens").map(|total| total.saturating_sub(cached.unwrap_or(0)));
    let turn = protocol::Usage {
        input_tokens: input,
        output_tokens: json_u64(last, "outputTokens"),
        cache_read_tokens: cached,
        cache_write_tokens: json_u64(last, "cacheWriteInputTokens"),
        reasoning_tokens: json_u64(last, "reasoningOutputTokens"),
    };
    (turn != protocol::Usage::default()).then_some(turn)
}

fn json_u64(obj: &serde_json::Map<String, Value>, key: &str) -> Option<u64> {
    obj.get(key).and_then(Value::as_u64)
}

#[cfg(test)]
mod tests {

    use super::*;

    fn decode(codec: &mut Codec, raw: &str) -> Decoded {
        codec.decode(&serde_json::from_str(raw).unwrap())
    }

    fn opened() -> Codec {
        let mut codec = Codec::default();
        codec.opened(&json!({"thread": {"id": "th1"}}));
        codec
    }

    #[test]
    fn steer_consumption_pairs_by_client_message_id() {
        let mut codec = opened();
        let start: Value =
            serde_json::from_slice(&codec.encode(1, &Command::Prompt("go".into())).unwrap())
                .unwrap();
        let start_id = start["id"].as_i64().unwrap();
        let _ = decode(
            &mut codec,
            &format!(
                r#"{{"id":{start_id},"result":{{"turn":{{"id":"tu1","status":"inProgress","items":[]}}}}}}"#
            ),
        );
        let steer: Value =
            serde_json::from_slice(&codec.encode(2, &Command::Steer("more".into())).unwrap())
                .unwrap();
        let steer_id = steer["id"].as_i64().unwrap();
        let client_id = steer["params"]["clientUserMessageId"].as_str().unwrap();
        let response = decode(
            &mut codec,
            &format!(r#"{{"id":{steer_id},"result":{{"turnId":"tu1"}}}}"#),
        );
        assert_eq!(
            response.events,
            vec![Native::Response {
                op: 2,
                result: Ok(NativeReply::default())
            }]
        );
        let item = format!(
            r#"{{"method":"item/started","params":{{"threadId":"th1","turnId":"tu1","item":{{"id":"u1","type":"userMessage","clientId":"{client_id}","content":[]}}}}}}"#
        );
        assert_eq!(
            decode(&mut codec, &item).events,
            vec![Native::SteerConsumed { op: 2 }]
        );
        // A completion of the same item is not a second consumption.
        assert!(
            decode(&mut codec, &item.replace("item/started", "item/completed"))
                .events
                .is_empty()
        );
    }

    #[test]
    fn session_open_uses_the_unrestricted_policy_in_the_task_directory() {
        let (method, params) = Codec::open_params(Path::new("/t/task_1"), Some("m"));
        assert_eq!(method, "thread/start");
        assert_eq!(
            params,
            json!({"cwd":"/t/task_1","approvalPolicy":"never","sandbox":"danger-full-access","model":"m"})
        );
        let (method, params) = Codec::open_params(Path::new("/t/task_2"), None);
        assert_eq!(method, "thread/start");
        assert_eq!(params["cwd"], "/t/task_2");
        assert!(params.get("threadId").is_none());
    }

    #[test]
    fn turns_are_started_and_interrupted_on_the_active_turn() {
        let mut codec = opened();
        let start: Value =
            serde_json::from_slice(&codec.encode(1, &Command::Prompt("go".into())).unwrap())
                .unwrap();
        assert_eq!(start["method"], "turn/start");
        assert_eq!(
            start["params"],
            json!({"threadId":"th1","input":[{"type":"text","text":"go"}]})
        );
        assert!(
            codec.encode(2, &Command::Interrupt).is_none(),
            "no turn id yet"
        );
        let id = start["id"].as_i64().unwrap();
        let decoded = decode(
            &mut codec,
            &format!(
                r#"{{"id":{id},"result":{{"turn":{{"id":"tu1","status":"inProgress","items":[]}}}}}}"#
            ),
        );
        assert_eq!(
            decoded.events,
            vec![
                Native::Response {
                    op: 1,
                    result: Ok(NativeReply::default())
                },
                Native::TurnStarted
            ]
        );
        let interrupt: Value =
            serde_json::from_slice(&codec.encode(3, &Command::Interrupt).unwrap()).unwrap();
        assert_eq!(interrupt["method"], "turn/interrupt");
        assert_eq!(
            interrupt["params"],
            json!({"threadId":"th1","turnId":"tu1"})
        );
        let steer: Value =
            serde_json::from_slice(&codec.encode(4, &Command::Steer("x".into())).unwrap()).unwrap();
        assert_eq!(steer["method"], "turn/steer");
        assert_eq!(steer["params"]["expectedTurnId"], "tu1");
        assert_eq!(
            steer["params"]["input"],
            json!([{"type":"text","text":"x"}])
        );
        assert_eq!(steer["params"]["clientUserMessageId"], "myrlet-steer-4");
    }

    #[test]
    fn only_this_threads_turn_completion_settles() {
        let mut codec = opened();
        assert!(decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"other","turn":{"id":"x","status":"completed","items":[]}}}"#
        )
        .events
        .is_empty());
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu1","status":"interrupted","items":[]}}}"#
            )
            .events,
            vec![Native::Settled { interrupted: true }]
        );
    }

    #[test]
    fn errors_and_server_requests_are_answered() {
        let mut codec = opened();
        let (id, _) = codec.request("thread/start", json!({}));
        let decoded = decode(
            &mut codec,
            &format!(
                r#"{{"id":{id},"error":{{"code":-32600,"message":"thread t already has an active writer"}}}}"#
            ),
        );
        assert_eq!(
            decoded.rpc,
            vec![(id, Err("thread t already has an active writer".into()))]
        );
        let approval = decode(
            &mut codec,
            r#"{"id":0,"method":"item/commandExecution/requestApproval","params":{}}"#,
        );
        let reply: Value = serde_json::from_slice(&approval.replies[0]).unwrap();
        assert_eq!(
            reply,
            json!({"jsonrpc":"2.0","id":0,"result":{"decision":"decline"}})
        );
        let input = decode(
            &mut codec,
            r#"{"id":"q","method":"item/tool/requestUserInput","params":{}}"#,
        );
        let reply: Value = serde_json::from_slice(&input.replies[0]).unwrap();
        assert_eq!(reply["error"]["code"], -32601);
        assert_eq!(reply["id"], "q");
    }

    /// The `turn/start` response and its `turn/started` notification both establish the same
    /// turn. The response is decoded first and the later duplicate notification is not new
    /// evidence, and the turn settles exactly once.
    #[test]
    fn the_turn_start_response_precedes_and_deduplicates_the_start_notification() {
        let mut codec = opened();
        let start: Value =
            serde_json::from_slice(&codec.encode(1, &Command::Prompt("go".into())).unwrap())
                .unwrap();
        let id = start["id"].as_i64().unwrap();
        let decoded = decode(
            &mut codec,
            &format!(
                r#"{{"id":{id},"result":{{"turn":{{"id":"tu1","status":"inProgress","items":[]}}}}}}"#
            ),
        );
        assert_eq!(
            decoded.events,
            vec![
                Native::Response {
                    op: 1,
                    result: Ok(NativeReply::default())
                },
                Native::TurnStarted
            ],
            "the response is decoded before the start it corroborates"
        );
        // The later notification names the same turn: it is a duplicate, not new evidence.
        assert!(decode(
            &mut codec,
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1"}}}"#
        )
        .events
        .is_empty());
        // Its completion settles exactly once.
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu1","status":"completed"}}}"#
            )
            .events,
            vec![Native::Settled { interrupted: false }]
        );
        // A duplicate completion after settlement is stale.
        assert!(decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu1","status":"completed"}}}"#
        )
        .events
        .is_empty());
        // A second start after settlement is a new turn, not a resurrection of the old one.
        let second: Value =
            serde_json::from_slice(&codec.encode(2, &Command::Prompt("again".into())).unwrap())
                .unwrap();
        let id = second["id"].as_i64().unwrap();
        assert_eq!(
            decode(
                &mut codec,
                &format!(
                    r#"{{"id":{id},"result":{{"turn":{{"id":"tu2","status":"inProgress","items":[]}}}}}}"#
                ),
            )
            .events,
            vec![
                Native::Response {
                    op: 2,
                    result: Ok(NativeReply::default())
                },
                Native::TurnStarted
            ]
        );
    }

    /// The notification-first order (a `turn/started` before the RPC answer) establishes the
    /// turn; the delayed answer then reconciles its own prompt without emitting a second start.
    #[test]
    fn a_notification_first_start_is_not_repeated_by_the_response() {
        let mut codec = opened();
        let start: Value =
            serde_json::from_slice(&codec.encode(1, &Command::Prompt("go".into())).unwrap())
                .unwrap();
        let id = start["id"].as_i64().unwrap();
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1"}}}"#
            )
            .events,
            vec![Native::TurnStarted]
        );
        assert_eq!(
            decode(
                &mut codec,
                &format!(
                    r#"{{"id":{id},"result":{{"turn":{{"id":"tu1","status":"inProgress","items":[]}}}}}}"#
                ),
            )
            .events,
            vec![Native::Response {
                op: 1,
                result: Ok(NativeReply::default())
            }],
            "the correlated answer still reconciles its prompt, without duplicate start evidence"
        );
    }

    /// A completion may precede the successful start response. The turn settles once, and the
    /// delayed response must not resurrect it.
    #[test]
    fn a_completion_before_its_response_cannot_be_resurrected() {
        let mut codec = opened();
        let start: Value =
            serde_json::from_slice(&codec.encode(1, &Command::Prompt("go".into())).unwrap())
                .unwrap();
        let id = start["id"].as_i64().unwrap();
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1"}}}"#
            )
            .events,
            vec![Native::TurnStarted]
        );
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu1","status":"completed"}}}"#
            )
            .events,
            vec![Native::Settled { interrupted: false }]
        );
        // The delayed successful response for the settled turn only reconciles its prompt.
        assert_eq!(
            decode(
                &mut codec,
                &format!(
                    r#"{{"id":{id},"result":{{"turn":{{"id":"tu1","status":"inProgress","items":[]}}}}}}"#
                ),
            )
            .events,
            vec![Native::Response {
                op: 1,
                result: Ok(NativeReply::default())
            }],
            "a settled turn is never reactivated by its late response"
        );
        // Interrupt has no active turn to address now.
        assert!(codec.encode(3, &Command::Interrupt).is_none());
    }

    /// Output belongs to the active turn. A foreign turn's late item is ignored, while an item
    /// with no turn id is attributed to the one turn that is provably active.
    #[test]
    fn notes_are_only_captured_for_the_active_turn() {
        let mut codec = opened();
        codec.encode(1, &Command::Prompt("go".into())).unwrap();
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1"}}}"#
            )
            .events,
            vec![Native::TurnStarted]
        );

        let note = |text: &str| Native::Note {
            text: Some(text.to_owned()),
            usage: None,
        };
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"type":"agentMessage","text":"current"}}}"#
            )
            .events,
            vec![note("current")]
        );
        assert!(decode(
            &mut codec,
            r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"older","item":{"type":"agentMessage","text":"stale"}}}"#
        )
        .events
        .is_empty());
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"item/completed","params":{"threadId":"th1","item":{"type":"agentMessage","text":"ungrouped-id"}}}"#
            )
            .events,
            vec![note("ungrouped-id")],
            "the active turn is the only possible owner when the id is absent"
        );
    }

    /// Usage is Round Result data: only the active turn's `last` delta is reported, with
    /// cached input removed from `inputTokens`. Earlier-turn and pre-start updates are ignored.
    #[test]
    fn usage_is_reported_only_for_the_active_turn() {
        let usage = |turn: Option<&str>| {
            let mut params = json!({
                "threadId": "th1",
                "tokenUsage": {"last": {
                    "inputTokens": 10,
                    "cachedInputTokens": 4,
                    "outputTokens": 2,
                    "cacheWriteInputTokens": 3,
                    "reasoningOutputTokens": 1,
                }},
            });
            if let Some(turn) = turn {
                params["turnId"] = json!(turn);
            }
            json!({"method": "thread/tokenUsage/updated", "params": params}).to_string()
        };
        let mut codec = opened();
        assert!(decode(&mut codec, &usage(Some("tu1"))).events.is_empty());
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1"}}}"#
            )
            .events,
            vec![Native::TurnStarted]
        );
        assert!(decode(&mut codec, &usage(Some("older"))).events.is_empty());
        let expected = protocol::Usage {
            input_tokens: Some(6),
            output_tokens: Some(2),
            cache_read_tokens: Some(4),
            cache_write_tokens: Some(3),
            reasoning_tokens: Some(1),
        };
        assert_eq!(
            decode(&mut codec, &usage(Some("tu1"))).events,
            vec![Native::Note {
                text: None,
                usage: Some(expected),
            }]
        );
        assert_eq!(
            decode(&mut codec, &usage(None)).events,
            vec![Native::Note {
                text: None,
                usage: Some(expected),
            }],
            "a missing turn id belongs to the one active turn"
        );
    }

    /// A response for a turn whose completion arrived first must stay fenced even after the
    /// bounded settled-id window no longer remembers that turn.
    #[test]
    fn a_delayed_start_response_cannot_revive_a_turn_past_the_settled_window() {
        let mut codec = opened();
        let mut first_id = None;
        for turn in 0..=SETTLED_TURNS {
            let start: Value = serde_json::from_slice(
                &codec
                    .encode(turn as u64 + 1, &Command::Prompt(format!("turn {turn}")))
                    .unwrap(),
            )
            .unwrap();
            let id = start["id"].as_i64().unwrap();
            first_id.get_or_insert(id);
            assert_eq!(
                decode(
                    &mut codec,
                    &format!(
                        r#"{{"method":"turn/completed","params":{{"threadId":"th1","turn":{{"id":"tu{turn}","status":"completed"}}}}}}"#
                    ),
                )
                .events,
                vec![Native::Settled { interrupted: false }],
                "completion before its start response still settles the turn"
            );
        }

        // The oldest settled turn is no longer in the bounded notification window. Its start
        // response is still correlated to an old prompt, but it must not become active again.
        let late = decode(
            &mut codec,
            &format!(
                r#"{{"id":{},"result":{{"turn":{{"id":"tu0","status":"inProgress","items":[]}}}}}}"#,
                first_id.unwrap()
            ),
        );
        assert_eq!(
            late.events,
            vec![Native::Response {
                op: 1,
                result: Ok(NativeReply::default())
            }]
        );

        // A genuinely newer prompt still establishes its own turn.
        let start: Value =
            serde_json::from_slice(&codec.encode(99, &Command::Prompt("newer".into())).unwrap())
                .unwrap();
        let id = start["id"].as_i64().unwrap();
        assert_eq!(
            decode(
                &mut codec,
                &format!(
                    r#"{{"id":{id},"result":{{"turn":{{"id":"tu-new","status":"inProgress","items":[]}}}}}}"#
                ),
            )
            .events,
            vec![
                Native::Response {
                    op: 99,
                    result: Ok(NativeReply::default())
                },
                Native::TurnStarted
            ]
        );
    }

    /// A late response for turn A, arriving after turn B started, must not restore A as the
    /// active turn, and must not emit start evidence for B or A.
    #[test]
    fn a_late_response_after_a_newer_turn_never_steals_ownership() {
        let mut codec = opened();
        let a: Value =
            serde_json::from_slice(&codec.encode(1, &Command::Prompt("a".into())).unwrap())
                .unwrap();
        let a_id = a["id"].as_i64().unwrap();
        // A's notification-first start, then its completion, then B's start.
        decode(
            &mut codec,
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tuA"}}}"#,
        );
        decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tuA","status":"completed"}}}"#,
        );
        let b: Value =
            serde_json::from_slice(&codec.encode(2, &Command::Prompt("b".into())).unwrap())
                .unwrap();
        let b_id = b["id"].as_i64().unwrap();
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tuB"}}}"#
            )
            .events,
            vec![Native::TurnStarted]
        );
        // A's delayed success must not touch B's ownership or emit stale start evidence.
        assert_eq!(
            decode(
                &mut codec,
                &format!(
                    r#"{{"id":{a_id},"result":{{"turn":{{"id":"tuA","status":"inProgress","items":[]}}}}}}"#
                ),
            )
            .events,
            vec![Native::Response {
                op: 1,
                result: Ok(NativeReply::default())
            }]
        );
        // Interrupt still targets B.
        let target: Value =
            serde_json::from_slice(&codec.encode(3, &Command::Interrupt).unwrap()).unwrap();
        assert_eq!(target["params"]["turnId"], "tuB");
        // B settles normally; the stale A response is still inert.
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tuB","status":"completed"}}}"#
            )
            .events,
            vec![Native::Settled { interrupted: false }]
        );
        assert!(decode(
            &mut codec,
            &format!(
                r#"{{"id":{b_id},"result":{{"turn":{{"id":"tuB","status":"inProgress","items":[]}}}}}}"#
            )
        )
        .events
        .iter()
        .all(|event| matches!(event, Native::Response { .. })));
    }

    /// A duplicate or late notification for a superseded turn is inert while a newer turn is
    /// active, and its completion does not settle the newer turn.
    #[test]
    fn stale_notifications_do_not_disturb_the_active_turn() {
        let mut codec = opened();
        decode(
            &mut codec,
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tuA"}}}"#,
        );
        decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tuA","status":"completed"}}}"#,
        );
        decode(
            &mut codec,
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tuB"}}}"#,
        );
        // A repeated B start, a late A start and a late A completion are all stale.
        assert!(decode(
            &mut codec,
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tuB"}}}"#
        )
        .events
        .is_empty());
        assert!(decode(
            &mut codec,
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tuA"}}}"#
        )
        .events
        .is_empty());
        assert!(decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tuA","status":"completed"}}}"#
        )
        .events
        .is_empty());
        // B is still the active turn, and its own completion settles it.
        let target: Value =
            serde_json::from_slice(&codec.encode(1, &Command::Interrupt).unwrap()).unwrap();
        assert_eq!(target["params"]["turnId"], "tuB");
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tuB","status":"completed"}}}"#
            )
            .events,
            vec![Native::Settled { interrupted: false }]
        );
    }

    /// Codec events driven through the Machine: a delayed response for a settled turn cannot
    /// resurrect it, and Close still converges on the genuinely idle execution.
    #[test]
    fn stale_codex_records_cannot_resurrect_a_settled_turn_in_the_machine() {
        use crate::harness::state::{Action, Machine};
        use crate::harness::HarnessKind;
        use protocol::{CompletionPolicy, ControlOperation};

        let mut codec = opened();
        let mut machine = Machine::new(
            HarnessKind::Codex.harness().profile,
            CompletionPolicy::Manual,
        );
        // The startup prompt is issued by the Machine (which creates the Op), then the codec
        // frames it as `turn/start`; the codec's own jsonrpc id is unrelated to the Op.
        machine.start("first".into());
        let prompt = serde_json::from_slice::<Value>(
            &codec.encode(1, &Command::Prompt("first".into())).unwrap(),
        )
        .unwrap();
        let prompt_id = prompt["id"].as_i64().unwrap();
        // The startup prompt is written and its turn starts, then settles.
        for event in decode(
            &mut codec,
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tuA"}}}"#,
        )
        .events
        {
            machine.native(event);
        }
        for event in decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tuA","status":"completed"}}}"#,
        )
        .events
        {
            machine.native(event);
        }
        // The startup prompt's ACK arrives late, after the turn it started has settled.
        let late = decode(
            &mut codec,
            &format!(
                r#"{{"id":{prompt_id},"result":{{"turn":{{"id":"tuA","status":"inProgress","items":[]}}}}}}"#
            ),
        );
        assert_eq!(
            late.events,
            vec![Native::Response {
                op: 1,
                result: Ok(NativeReply::default())
            }],
            "no start evidence is fabricated for a settled turn"
        );
        for event in late.events {
            machine.native(event);
        }
        assert!(
            machine.control_available(),
            "a stale response cannot resurrect the settled turn"
        );
        assert_eq!(machine.open_round(), None);
        // Close drains the genuinely idle execution.
        let close = protocol::TaskControlPayload {
            task_id: protocol::TaskId::new("N4B7A84A56W85H5E").unwrap(),
            request_id: "close".into(),
            operation: ControlOperation::Close,
            message: None,
            after_round: None,
        };
        assert!(machine
            .control(1, &close)
            .iter()
            .any(|action| matches!(action, Action::CloseStdin)));
    }
    #[test]
    fn managed_child_thread_keeps_background_pending_without_polluting_parent() {
        let mut codec = opened();
        assert!(decode(
            &mut codec,
            r#"{"method":"item/started","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c1","type":"collabAgentToolCall","tool":"spawnAgent","status":"inProgress","senderThreadId":"th1","receiverThreadIds":[],"agentsStates":{}}}}"#
        )
        .events
        .is_empty());
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c1","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child1"],"agentsStates":{"child1":{"status":"pendingInit","message":null}}}}}"#
            )
            .events,
            vec![Native::ChildAgentsChanged { active: 1 }]
        );
        // Parent ends first while the managed child keeps running.
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu1","status":"completed"}}}"#
            )
            .events,
            vec![Native::Settled { interrupted: false }]
        );
        // Child turn messages and usage never become parent Round facts.
        assert!(decode(
            &mut codec,
            r#"{"method":"item/completed","params":{"threadId":"child1","turnId":"ct1","item":{"type":"agentMessage","text":"CHILD ONLY"}}}"#
        )
        .events
        .is_empty());
        assert!(decode(
            &mut codec,
            r#"{"method":"thread/tokenUsage/updated","params":{"threadId":"child1","turnId":"ct1","tokenUsage":{"last":{"inputTokens":9,"outputTokens":4}}}}"#
        )
        .events
        .is_empty());
        // The child completion drains the pending set; the parent is not woken.
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"turn/completed","params":{"threadId":"child1","turn":{"id":"ct1","status":"completed"}}}"#
            )
            .events,
            vec![Native::ChildAgentsChanged { active: 0 }]
        );
    }

    #[test]
    fn unmanaged_or_failed_child_threads_are_handled_explicitly() {
        let mut codec = opened();
        // An unrelated thread is never tracked.
        assert!(decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"stranger","turn":{"id":"x","status":"completed"}}}"#
        )
        .events
        .is_empty());
        // A failed child turn still drains its managed background entry.
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c2","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child2"],"agentsStates":{"child2":{"status":"running","message":null}}}}}"#
            )
            .events,
            vec![Native::ChildAgentsChanged { active: 1 }]
        );
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"turn/completed","params":{"threadId":"child2","turn":{"id":"ct2","status":"failed"}}}"#
            )
            .events,
            vec![Native::ChildAgentsChanged { active: 0 }]
        );
        // A terminal agentsStates update is also conclusive.
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c3","type":"collabAgentToolCall","tool":"resumeAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child3"],"agentsStates":{"child3":{"status":"running","message":null}}}}}"#
            )
            .events,
            vec![Native::ChildAgentsChanged { active: 1 }]
        );
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c4","type":"collabAgentToolCall","tool":"closeAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child3"],"agentsStates":{"child3":{"status":"completed","message":null}}}}}"#
            )
            .events,
            vec![Native::ChildAgentsChanged { active: 0 }]
        );
    }
    #[test]
    fn terminal_child_is_not_revived_by_stale_running_agents_states() {
        let mut codec = opened();
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c1","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child1"],"agentsStates":{"child1":{"status":"running","message":null}}}}}"#
            )
            .events,
            vec![Native::ChildAgentsChanged { active: 1 }]
        );
        // Terminal evidence for the child is monotonic.
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"turn/completed","params":{"threadId":"child1","turn":{"id":"ct1","status":"completed"}}}"#
            )
            .events,
            vec![Native::ChildAgentsChanged { active: 0 }]
        );
        for stale in [
            r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c2","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child1"],"agentsStates":{"child1":{"status":"running","message":null}}}}}"#,
            r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c3","type":"collabAgentToolCall","tool":"closeAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child1"],"agentsStates":{"child1":{"status":"running","message":null}}}}}"#,
        ] {
            assert!(
                decode(&mut codec, stale).events.is_empty(),
                "stale running state must not revive a terminal child: {stale}"
            );
        }
        // New explicit parent/child work is still tracked normally.
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c4","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child2"],"agentsStates":{"child2":{"status":"running","message":null}}}}}"#
            )
            .events,
            vec![Native::ChildAgentsChanged { active: 1 }]
        );
    }

    #[test]
    fn resumed_child_reopens_terminal_state_and_blocks_parent_settlement() {
        use crate::harness::state::{Action, Machine};
        use crate::harness::HarnessKind;
        use protocol::{CompletionPolicy, LifecycleEvent};

        let mut codec = opened();
        let mut machine = Machine::new(
            HarnessKind::Codex.harness().profile,
            CompletionPolicy::Manual,
        );
        let _ = machine.start("startup".into());

        // Parent turn starts, spawns an explicit managed child, and the child finishes while
        // the parent turn is still active.
        for raw in [
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1","status":"inProgress"}}}"#,
            r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c1","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child1"],"agentsStates":{"child1":{"status":"running","message":null}}}}}"#,
            r#"{"method":"turn/completed","params":{"threadId":"child1","turn":{"id":"ct1","status":"completed"}}}"#,
        ] {
            let events = decode(&mut codec, raw).events;
            for event in events {
                let _ = machine.native(event);
            }
        }
        assert_eq!(machine.open_round(), Some(1));

        // The parent explicitly resumes the same managed child thread through resumeAgent.
        let resumed = decode(
            &mut codec,
            r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c2","type":"collabAgentToolCall","tool":"resumeAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child1"],"agentsStates":{"child1":{"status":"running","message":null}}}}}"#,
        );
        assert_eq!(
            resumed.events,
            vec![Native::ChildAgentsChanged { active: 1 }],
            "a fresh resumeAgent item reopens the child instead of being suppressed as stale"
        );
        for event in resumed.events {
            let _ = machine.native(event);
        }

        // The parent foreground turn finishes before the resumed child. The Round must stay
        // open until the resumed child reaches terminal state.
        let parent_done = decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu1","status":"completed"}}}"#,
        );
        assert_eq!(
            parent_done.events,
            vec![Native::Settled { interrupted: false }]
        );
        let mut settled = false;
        for event in parent_done.events {
            for action in machine.native(event) {
                if matches!(
                    action,
                    Action::Lifecycle {
                        event: LifecycleEvent::Settle { .. },
                        ..
                    }
                ) {
                    settled = true;
                }
            }
        }
        assert!(!settled, "resumed child must keep the parent Round open");
        assert_eq!(machine.open_round(), Some(1));

        // The resumed child starts and later completes its fresh turn.
        for event in decode(
            &mut codec,
            r#"{"method":"turn/started","params":{"threadId":"child1","turn":{"id":"ct2","status":"inProgress"}}}"#,
        )
        .events
        {
            let _ = machine.native(event);
        }
        let child_done = decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"child1","turn":{"id":"ct2","status":"completed"}}}"#,
        );
        assert_eq!(
            child_done.events,
            vec![Native::ChildAgentsChanged { active: 0 }]
        );
        for event in child_done.events {
            let _ = machine.native(event);
        }
        assert_eq!(machine.open_round(), None);
        assert!(machine.control_available());
    }
    #[test]
    fn pending_child_resyncs_to_next_round_after_interrupt_and_send_input() {
        use crate::harness::state::{Action, Machine};
        use crate::harness::HarnessKind;
        use protocol::{
            CompletionPolicy, ControlOperation, LifecycleEvent, TaskControlPayload, TaskId,
        };

        let mut codec = opened();
        let mut machine = Machine::new(
            HarnessKind::Codex.harness().profile,
            CompletionPolicy::Manual,
        );
        let _ = machine.start("startup".into());

        // Round 1: parent starts and spawns an explicit child that remains active.
        for raw in [
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1","status":"inProgress"}}}"#,
            r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c1","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child1"],"agentsStates":{"child1":{"status":"running","message":null}}}}}"#,
        ] {
            for event in decode(&mut codec, raw).events {
                let _ = machine.native(event);
            }
        }
        assert_eq!(machine.open_round(), Some(1));

        // Interrupt settles Round 1 while child1 is still active. The Machine clears its
        // per-Round count while the Codec keeps child1's identity and pending membership until
        // the next outbound Round-starting prompt.
        let interrupt = TaskControlPayload {
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            request_id: "interrupt-round-1".into(),
            operation: ControlOperation::Interrupt,
            message: None,
            after_round: None,
        };
        let _ = machine.control(1, &interrupt);
        let aborted = decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu1","status":"interrupted"}}}"#,
        );
        assert_eq!(aborted.events, vec![Native::Settled { interrupted: true }]);
        for event in aborted.events {
            let _ = machine.native(event);
        }
        assert_eq!(machine.open_round(), None);

        // Round 2 appends into the same live Session and starts a fresh parent turn.
        let append = TaskControlPayload {
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            request_id: "append-round-2".into(),
            operation: ControlOperation::Append,
            message: Some("send input to child".into()),
            after_round: Some(1),
        };
        let _ = machine.control(2, &append);
        assert!(
            codec
                .encode(3, &Command::Prompt("send input to child".into()))
                .is_some(),
            "the idle Append frames a new turn/start prompt"
        );
        for event in decode(
            &mut codec,
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu2","status":"inProgress"}}}"#,
        )
        .events
        {
            let _ = machine.native(event);
        }
        assert_eq!(machine.open_round(), Some(2));

        // sendInput targets child1 and re-associates it with the new Round. The absolute
        // active count must be emitted for Round 2.
        let send_input = decode(
            &mut codec,
            r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu2","item":{"id":"c2","type":"collabAgentToolCall","tool":"sendInput","status":"completed","senderThreadId":"th1","receiverThreadIds":["child1"],"agentsStates":{"child1":{"status":"running","message":null}}}}}"#,
        );
        assert_eq!(
            send_input.events,
            vec![Native::ChildAgentsChanged { active: 1 }],
            "fresh child collaboration evidence resynchronizes the new Round's absolute count"
        );
        for event in send_input.events {
            let _ = machine.native(event);
        }

        // The Round 2 parent foreground turn finishes before the reused child. The Round
        // must remain open until that child becomes terminal.
        let parent_done = decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu2","status":"completed"}}}"#,
        );
        assert_eq!(
            parent_done.events,
            vec![Native::Settled { interrupted: false }]
        );
        let mut settled = false;
        for event in parent_done.events {
            for action in machine.native(event) {
                if matches!(
                    action,
                    Action::Lifecycle {
                        event: LifecycleEvent::Settle { .. },
                        ..
                    }
                ) {
                    settled = true;
                }
            }
        }
        assert!(!settled, "reused child must keep Round 2 open");
        assert_eq!(machine.open_round(), Some(2));

        // The child later completes, allowing Round 2 to settle normally.
        let child_done = decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"child1","turn":{"id":"ct1","status":"completed"}}}"#,
        );
        assert_eq!(
            child_done.events,
            vec![Native::ChildAgentsChanged { active: 0 }]
        );
        for event in child_done.events {
            let _ = machine.native(event);
        }
        assert_eq!(machine.open_round(), None);
    }

    #[test]
    fn previous_round_child_does_not_block_next_round_settlement() {
        use crate::harness::state::{Action, Machine};
        use crate::harness::HarnessKind;
        use protocol::{
            CompletionPolicy, ControlOperation, LifecycleEvent, TaskControlPayload, TaskId,
        };

        let mut codec = opened();
        let mut machine = Machine::new(
            HarnessKind::Codex.harness().profile,
            CompletionPolicy::Manual,
        );
        let _ = machine.start("startup".into());

        // Round 1: the parent starts and spawns childA, which remains active.
        for raw in [
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1","status":"inProgress"}}}"#,
            r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c1","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["childA"],"agentsStates":{"childA":{"status":"running","message":null}}}}}"#,
        ] {
            for event in decode(&mut codec, raw).events {
                let _ = machine.native(event);
            }
        }
        assert_eq!(machine.open_round(), Some(1));

        // Interrupt settles Round 1 while childA is still active.
        let interrupt = TaskControlPayload {
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            request_id: "interrupt-round-1".into(),
            operation: ControlOperation::Interrupt,
            message: None,
            after_round: None,
        };
        let _ = machine.control(1, &interrupt);
        let aborted = decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu1","status":"interrupted"}}}"#,
        );
        assert_eq!(aborted.events, vec![Native::Settled { interrupted: true }]);
        for event in aborted.events {
            let _ = machine.native(event);
        }
        assert_eq!(machine.open_round(), None);

        // Round 2 appends into the same live Session and starts a fresh parent turn.
        let append = TaskControlPayload {
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            request_id: "append-round-2".into(),
            operation: ControlOperation::Append,
            message: Some("start another child".into()),
            after_round: Some(1),
        };
        let _ = machine.control(2, &append);
        assert!(
            codec
                .encode(3, &Command::Prompt("start another child".into()))
                .is_some(),
            "the idle Append frames a new turn/start prompt"
        );
        for event in decode(
            &mut codec,
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu2","status":"inProgress"}}}"#,
        )
        .events
        {
            let _ = machine.native(event);
        }
        assert_eq!(machine.open_round(), Some(2));

        // childB belongs to Round 2; childA remains alive from Round 1 and is not counted.
        let spawn_b = decode(
            &mut codec,
            r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu2","item":{"id":"c2","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["childB"],"agentsStates":{"childB":{"status":"running","message":null}}}}}"#,
        );
        assert_eq!(
            spawn_b.events,
            vec![Native::ChildAgentsChanged { active: 1 }],
            "Round 1's live child must not be included in Round 2's count"
        );
        for event in spawn_b.events {
            let _ = machine.native(event);
        }

        // The Round 2 foreground turn ends, but childB keeps the Round open.
        let parent_done = decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu2","status":"completed"}}}"#,
        );
        assert_eq!(
            parent_done.events,
            vec![Native::Settled { interrupted: false }]
        );
        let mut settled = false;
        for event in parent_done.events {
            for action in machine.native(event) {
                if matches!(
                    action,
                    Action::Lifecycle {
                        event: LifecycleEvent::Settle { .. },
                        ..
                    }
                ) {
                    settled = true;
                }
            }
        }
        assert!(!settled, "Round 2's own child must still gate settlement");
        assert_eq!(machine.open_round(), Some(2));

        // childB completes before childA; Round 2 settles without waiting for Round 1's child.
        let child_b_done = decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"childB","turn":{"id":"ctB","status":"completed"}}}"#,
        );
        assert_eq!(
            child_b_done.events,
            vec![Native::ChildAgentsChanged { active: 0 }]
        );
        let mut round_two_settled = false;
        for event in child_b_done.events {
            for action in machine.native(event) {
                if matches!(
                    action,
                    Action::Lifecycle {
                        event: LifecycleEvent::Settle {
                            round_number: 2,
                            ..
                        },
                        ..
                    }
                ) {
                    round_two_settled = true;
                }
            }
        }
        assert!(
            round_two_settled,
            "Round 2 must settle when childB finishes even while childA is still alive"
        );
        assert_eq!(machine.open_round(), None);

        // childA's later completion is terminal bookkeeping only; the settled Round stays final.
        let child_a_done = decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"childA","turn":{"id":"ctA","status":"completed"}}}"#,
        );
        assert_eq!(
            child_a_done.events,
            vec![Native::ChildAgentsChanged { active: 0 }]
        );
        for event in child_a_done.events {
            let _ = machine.native(event);
        }
        assert_eq!(machine.open_round(), None);
    }

    #[test]
    fn second_parent_turn_in_one_open_round_keeps_pending_children() {
        use crate::harness::state::{Action, Machine};
        use crate::harness::HarnessKind;
        use protocol::{CompletionPolicy, LifecycleEvent};

        let mut codec = opened();
        let mut machine = Machine::new(
            HarnessKind::Codex.harness().profile,
            CompletionPolicy::Manual,
        );
        let _ = machine.start("startup".into());

        // Round 1: the parent starts and spawns childA and childB.
        for raw in [
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1","status":"inProgress"}}}"#,
            r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c1","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["childA","childB"],"agentsStates":{"childA":{"status":"running","message":null},"childB":{"status":"running","message":null}}}}}"#,
        ] {
            for event in decode(&mut codec, raw).events {
                let _ = machine.native(event);
            }
        }
        assert_eq!(machine.open_round(), Some(1));

        // Parent T1 completes normally, but both children keep the Round open.
        let parent_one_done = decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu1","status":"completed"}}}"#,
        );
        assert_eq!(
            parent_one_done.events,
            vec![Native::Settled { interrupted: false }]
        );
        let mut settled = false;
        for event in parent_one_done.events {
            for action in machine.native(event) {
                if matches!(
                    action,
                    Action::Lifecycle {
                        event: LifecycleEvent::Settle { .. },
                        ..
                    }
                ) {
                    settled = true;
                }
            }
        }
        assert!(!settled, "active children keep Round 1 open after T1");
        assert_eq!(machine.open_round(), Some(1));

        // A second parent turn starts inside the same open Round, without an outbound Prompt
        // (for example a child sends input to the inactive parent thread).
        for event in decode(
            &mut codec,
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu2","status":"inProgress"}}}"#,
        )
        .events
        {
            let _ = machine.native(event);
        }
        assert_eq!(machine.open_round(), Some(1));

        // childA completes while childB is still running: the count must remain one.
        let child_a_done = decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"childA","turn":{"id":"ctA","status":"completed"}}}"#,
        );
        assert_eq!(
            child_a_done.events,
            vec![Native::ChildAgentsChanged { active: 1 }],
            "T2 inside the same Round must not drop childB from the pending count"
        );
        for event in child_a_done.events {
            let _ = machine.native(event);
        }

        // T2 completing still waits for childB; the Round must not settle early.
        let parent_two_done = decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu2","status":"completed"}}}"#,
        );
        assert_eq!(
            parent_two_done.events,
            vec![Native::Settled { interrupted: false }]
        );
        let mut settled = false;
        for event in parent_two_done.events {
            for action in machine.native(event) {
                if matches!(
                    action,
                    Action::Lifecycle {
                        event: LifecycleEvent::Settle { .. },
                        ..
                    }
                ) {
                    settled = true;
                }
            }
        }
        assert!(!settled, "childB still gates Round 1 settlement after T2");
        assert_eq!(machine.open_round(), Some(1));

        // childB drains last, then the single open Round settles once.
        let child_b_done = decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"childB","turn":{"id":"ctB","status":"completed"}}}"#,
        );
        assert_eq!(
            child_b_done.events,
            vec![Native::ChildAgentsChanged { active: 0 }]
        );
        let mut round_one_settled = false;
        for event in child_b_done.events {
            for action in machine.native(event) {
                if matches!(
                    action,
                    Action::Lifecycle {
                        event: LifecycleEvent::Settle {
                            round_number: 1,
                            ..
                        },
                        ..
                    }
                ) {
                    round_one_settled = true;
                }
            }
        }
        assert!(
            round_one_settled,
            "Round 1 settles only after childB drains"
        );
        assert_eq!(machine.open_round(), None);
    }
}
