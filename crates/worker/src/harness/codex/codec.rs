//! Codex App Server (`codex app-server`, stdio JSON-RPC 2.0). Method and field names are
//! the 0.172.0 generated schema's: `initialize`/`initialized`, `thread/start`,
//! `turn/start|steer`, and the `turn/started`/`turn/completed` notifications.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{json, Map, Value};

use crate::harness::codec::{line, text, Decoded};
use crate::harness::state::{Command, Native, NativeReply, Op};

/// The unrestricted launch policy: the thread equivalent of
/// `--dangerously-bypass-approvals-and-sandbox`.
const APPROVAL_POLICY: &str = "never";
const SANDBOX: &str = "danger-full-access";

#[derive(Debug, Default)]
pub struct Codec {
    next_id: i64,
    pending: HashMap<i64, Op>,
    thread_id: Option<String>,
    turn_id: Option<String>,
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
                        // The response is emitted first so the machine reconciles the prompt
                        // that owns the optimistic turn before the start record corroborates
                        // it; a late response for an older prompt therefore cannot be mistaken
                        // for evidence of a newer turn.
                        let started = result.as_ref().ok().and_then(turn_id).map(str::to_owned);
                        decoded.events.push(Native::Response {
                            op,
                            result: result.map(|_| NativeReply::default()),
                        });
                        if let Some(turn) = started {
                            self.turn_id = Some(turn);
                            decoded.events.push(Native::TurnStarted);
                        }
                    }
                    None => decoded.rpc.push((id, result)),
                }
            }
            (None, None) => {}
        }
        decoded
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
                if let Some(turn) = turn_id(params) {
                    self.turn_id = Some(turn.to_owned());
                    decoded.events.push(Native::TurnStarted);
                }
            }
            "turn/completed" => {
                let completed = turn_id(params);
                if self.turn_id.is_none() || completed == self.turn_id.as_deref() {
                    self.turn_id = None;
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
    /// turn. However they interleave, the correlated response precedes the start evidence, so
    /// an older prompt's late ACK can never be read as a newer turn's start.
    #[test]
    fn the_turn_start_response_precedes_the_start_notification() {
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
        // The later notification names the same turn and only corroborates it.
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1"}}}"#
            )
            .events,
            vec![Native::TurnStarted]
        );
        // Its completion settles exactly once.
        assert_eq!(
            decode(
                &mut codec,
                r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu1","status":"completed"}}}"#
            )
            .events,
            vec![Native::Settled]
        );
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
}
