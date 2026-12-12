//! Codex App Server (`codex app-server`, stdio JSON-RPC 2.0). Method and field names are
//! the 0.172.0 generated schema's: `initialize`/`initialized`, `thread/start`,
//! `turn/start|steer`, and the `turn/started`/`turn/completed` notifications.

use std::collections::{HashMap, VecDeque};
use std::path::Path;

use serde_json::{json, Map, Value};

use crate::harness::codec::{line, text, Decoded};
use crate::harness::state::{Command, Native, NativeReply, Op};

/// The unrestricted launch policy: the thread equivalent of
/// `--dangerously-bypass-approvals-and-sandbox`.
const APPROVAL_POLICY: &str = "never";
const SANDBOX: &str = "danger-full-access";
/// Settled turn ids remembered to fence delayed responses and duplicate records. Turn ids
/// are opaque and only compared, so a small bounded window is enough.
const SETTLED_TURNS: usize = 32;

#[derive(Debug, Default)]
pub struct Codec {
    next_id: i64,
    pending: HashMap<i64, Op>,
    thread_id: Option<String>,
    turn_id: Option<String>,
    /// Native turns that already settled, newest last. A delayed `turn/start` response or a
    /// duplicate lifecycle record must never make one active again.
    settled: VecDeque<String>,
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
        let (method, params) = match command {
            Command::Prompt(message) => (
                "turn/start",
                json!({"threadId": thread, "input": input(message)}),
            ),
            Command::Steer(message) => (
                "turn/steer",
                json!({"threadId": thread, "expectedTurnId": self.turn_id.clone()?, "input": input(message)}),
            ),
            Command::FollowUp(_) | Command::ClearQueue => return None,
        };
        let (id, bytes) = self.request(method, params);
        self.pending.insert(id, op);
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
                    Some(op) => {
                        // The correlated answer is always emitted so its own prompt is
                        // reconciled. Turn ownership then follows this response's turn id:
                        // a response may start that turn only if it has not settled and no
                        // newer turn owns control, so a delayed or duplicate response can
                        // never resurrect a settled turn or overwrite a newer active one.
                        let started = result.as_ref().ok().and_then(turn_id).map(str::to_owned);
                        decoded.events.push(Native::Response {
                            op,
                            result: result.map(|_| NativeReply::default()),
                        });
                        if let Some(turn) = started {
                            if self.adopt(&turn) {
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
    /// A turn that already settled can never become active again, and a different turn
    /// already holding control is not displaced by a late record: only the turn the server
    /// most recently established may own `turn_id` (and therefore `turn/steer`).
    fn adopt(&mut self, turn: &str) -> bool {
        if self.is_settled(turn) || self.turn_id.as_deref() == Some(turn) {
            return false;
        }
        if self.turn_id.is_some() {
            // A new turn can only start after the previous completion, which clears
            // `turn_id`; while one is active a different start is stale or replayed.
            return false;
        }
        self.turn_id = Some(turn.to_owned());
        true
    }

    /// Whether `turn`'s completion is the current turn settling.
    ///
    /// A completion for the active turn settles it; with no active turn id (fresh execution
    /// or a turn already cleared) any not-yet-settled turn settles, preserving the legacy
    /// `turn_id.is_none()` case. An already-settled, superseded or foreign turn is stale.
    fn completes(&self, turn: &str) -> bool {
        !self.is_settled(turn) && self.turn_id.as_deref().is_none_or(|active| active == turn)
    }

    fn is_settled(&self, turn: &str) -> bool {
        self.settled.iter().any(|settled| settled == turn)
    }

    fn mark_settled(&mut self, turn: &str) {
        if self.is_settled(turn) {
            return;
        }
        if self.settled.len() >= SETTLED_TURNS {
            self.settled.pop_front();
        }
        self.settled.push_back(turn.to_owned());
    }

    fn notification_event(&mut self, method: &str, record: &Value, decoded: &mut Decoded) {
        let params = record.get("params").unwrap_or(&Value::Null);
        // Only this execution's thread; nested agents run on other threads.
        let ours =
            self.thread_id.is_some() && text(params, "threadId") == self.thread_id.as_deref();
        if !ours {
            return;
        }
        match method {
            "turn/started" => {
                // A repeated start for the active turn is not new evidence, and a start for a
                // turn that already settled (a late or replayed notification) must not revive
                // it or displace the current turn.
                if let Some(turn) = turn_id(params) {
                    if self.adopt(turn) {
                        decoded.events.push(Native::TurnStarted);
                    }
                }
            }
            "turn/completed" => {
                let completed = turn_id(params);
                // Only the current turn's completion settles it; an already-settled,
                // superseded or unknown turn's completion is a stale record. A completion
                // that precedes the start evidence still settles, because the id is the one
                // the active turn will own.
                if completed.is_some_and(|turn| self.completes(turn)) {
                    if let Some(turn) = completed {
                        self.mark_settled(turn);
                    }
                    self.turn_id = None;
                    decoded.events.push(Native::Settled);
                } else if completed.is_none() && self.turn_id.is_none() {
                    // A completion without a turn id settles an execution whose turn was
                    // never identified (for example after a restart that lost the id).
                    decoded.events.push(Native::Settled);
                }
            }
            _ => {}
        }
    }
}

fn input(message: &str) -> Value {
    json!([{"type": "text", "text": message}])
}

fn turn_id(value: &Value) -> Option<&str> {
    value.get("turn").and_then(|turn| text(turn, "id"))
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
    fn turns_are_started_and_steered_on_the_active_turn() {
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
            codec.encode(2, &Command::Steer("s".into())).is_none(),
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
        let steer: Value =
            serde_json::from_slice(&codec.encode(3, &Command::Steer("s".into())).unwrap()).unwrap();
        assert_eq!(steer["params"]["expectedTurnId"], "tu1");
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
            vec![Native::Settled]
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
            vec![Native::Settled]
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
            vec![Native::Settled]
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
        // Steering has no active turn to address now.
        assert!(codec.encode(3, &Command::Steer("s".into())).is_none());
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
        // Steer still targets B.
        let steer: Value =
            serde_json::from_slice(&codec.encode(3, &Command::Steer("s".into())).unwrap()).unwrap();
        assert_eq!(steer["params"]["expectedTurnId"], "tuB");
        // B settles normally; the stale A response is still inert.
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tuB","status":"completed"}}}"#
            )
            .events,
            vec![Native::Settled]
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
        let steer: Value =
            serde_json::from_slice(&codec.encode(1, &Command::Steer("s".into())).unwrap()).unwrap();
        assert_eq!(steer["params"]["expectedTurnId"], "tuB");
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tuB","status":"completed"}}}"#
            )
            .events,
            vec![Native::Settled]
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
        assert_eq!(
            machine.execution_state(),
            Some(protocol::ExecutionState::Idle),
            "a stale response cannot resurrect the settled turn"
        );
        // Close drains the genuinely idle execution.
        let close = protocol::TaskControlPayload {
            task_id: protocol::TaskId::new("N4B7A84A56W85H5E"),
            request_id: "close".into(),
            operation: ControlOperation::Close,
            message: None,
            delivery: None,
        };
        assert!(machine
            .control(1, &close)
            .iter()
            .any(|action| matches!(action, Action::CloseStdin)));
    }
}
