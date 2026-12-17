//! Claude Code bidirectional Stream JSON (`claude -p --input-format stream-json
//! --output-format stream-json`): user messages on stdin; `result` ends each turn.
//! CLI-initiated `control_request`s are declined because no user is present.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::{json, Value};
use uuid::Uuid;

use crate::harness::codec::{line, text, Decoded};
use crate::harness::state::{Command, Native, NativeReply, Op};

/// Capability names advertised by `system/init` for the protocol behavior this codec uses.
const CAP_MSG_LIFECYCLE: &str = "msg_lifecycle_v1";
const CAP_INTERRUPT_RECEIPT: &str = "interrupt_receipt_v1";
const CAP_INTERRUPT_CANCEL_QUEUED: &str = "interrupt_cancel_queued_v1";

#[derive(Debug, Default)]
pub struct Codec {
    /// Claude interrupt control requests awaiting their correlated `control_response` receipt.
    pending_interrupts: HashMap<String, Op>,
    /// Native steers keyed by the UUID sent on the user message.
    steers: HashMap<String, Op>,
    /// Harness-reported background tasks for the execution drain gate.
    background: BackgroundTracker,
}

/// Claude Code reports background tasks through an authoritative live-set snapshot plus
/// per-task start/notification events. Foreground task events are excluded from gating.
#[derive(Debug, Default)]
struct BackgroundTracker {
    /// Last `background_tasks_changed` snapshot, authoritative once received. Once a
    /// snapshot has arrived, per-task edges never mutate or resurrect entries in it.
    snapshot: Option<BTreeSet<String>>,
    /// Background tasks seen started before any full snapshot, used only as a fallback.
    started: BTreeSet<String>,
    /// Task ids observed as foreground; their notifications never gate settlement.
    foreground: HashSet<String>,
    /// A background `task_notification` was delivered to the Harness, so Claude Code
    /// can still start its closing task-notification turn after the snapshot drains.
    notification_turn_expected: bool,
}

impl BackgroundTracker {
    fn pending(&self) -> usize {
        match &self.snapshot {
            Some(snapshot) => snapshot.len(),
            None => self.started.len(),
        }
    }

    fn changed(&self, before: usize) -> Option<(usize, bool)> {
        let now = self.pending();
        (now != before).then_some((now, self.notification_turn_expected))
    }

    fn snapshot(&mut self, record: &Value) -> Option<(usize, bool)> {
        let before = self.pending();
        let tasks = record.get("tasks")?.as_array()?;
        let ids: BTreeSet<String> = tasks
            .iter()
            .filter_map(|task| text(task, "task_id").map(str::to_owned))
            .collect();
        self.started.clear();
        self.snapshot = Some(ids);
        self.changed(before)
    }

    fn task_started(&mut self, record: &Value) -> Option<(usize, bool)> {
        let before = self.pending();
        let id = text(record, "task_id")?;
        match record.get("is_backgrounded").and_then(Value::as_bool) {
            Some(true) => {
                self.foreground.remove(id);
                // Pre-snapshot fallback only: a delayed edge must not overwrite a newer
                // authoritative live-set snapshot or resurrect an already-finished task.
                if self.snapshot.is_none() {
                    self.started.insert(id.to_owned());
                }
            }
            Some(false) => {
                self.foreground.insert(id.to_owned());
            }
            None => {}
        }
        self.changed(before)
    }

    fn task_notification(&mut self, record: &Value) -> Option<(usize, bool)> {
        let before = self.pending();
        let id = text(record, "task_id")?;
        if self.foreground.remove(id) {
            return None;
        }
        let known_background = match &self.snapshot {
            Some(snapshot) => snapshot.contains(id),
            None => self.started.contains(id),
        };
        if known_background {
            self.notification_turn_expected = true;
        }
        if self.snapshot.is_none() {
            self.started.remove(id);
        }
        self.changed(before)
    }

    fn notification_answered(&mut self) {
        self.notification_turn_expected = false;
    }
}

impl Codec {
    /// Frame a protocol-neutral command. Running steers are ordinary stream-json user
    /// messages with an explicit `priority: "next"` and a UUID for consumption/lifecycle
    /// correlation; interrupts are native control requests with `cancel_queued: true`.
    pub fn encode(&mut self, op: Op, command: &Command) -> Option<Vec<u8>> {
        match command {
            Command::Prompt(message) => Some(line(&json!({
                "type": "user",
                "message": {"role": "user", "content": message},
                "parent_tool_use_id": null,
            }))),
            Command::Steer(message) => {
                let uuid = Uuid::new_v4().to_string();
                self.steers.insert(uuid.clone(), op);
                Some(line(&json!({
                    "type": "user",
                    "uuid": uuid,
                    "priority": "next",
                    "message": {"role": "user", "content": message},
                    "parent_tool_use_id": null,
                })))
            }
            Command::Interrupt => {
                let request_id = format!("myrlet-interrupt-{op}");
                self.pending_interrupts.insert(request_id.clone(), op);
                Some(line(&json!({
                    "type": "control_request",
                    "request_id": request_id,
                    "request": {"subtype": "interrupt", "cancel_queued": true},
                })))
            }
            Command::ClearQueue => None,
        }
    }

    pub fn decode(&mut self, record: &Value) -> Decoded {
        let mut decoded = Decoded::default();
        match text(record, "type") {
            Some("system") => match text(record, "subtype") {
                Some("init") => {
                    let capabilities: Vec<&str> = record
                        .get("capabilities")
                        .and_then(Value::as_array)
                        .map(|values| values.iter().filter_map(Value::as_str).collect())
                        .unwrap_or_default();
                    decoded.events.push(Native::Capabilities {
                        steer: capabilities.contains(&CAP_MSG_LIFECYCLE),
                        interrupt: capabilities.contains(&CAP_INTERRUPT_RECEIPT)
                            && capabilities.contains(&CAP_INTERRUPT_CANCEL_QUEUED),
                    });
                    decoded.events.push(Native::TurnStarted);
                }
                Some("background_tasks_changed") => {
                    if let Some((pending, notification_turn)) = self.background.snapshot(record) {
                        decoded.events.push(Native::BackgroundChanged {
                            pending,
                            notification_turn,
                        });
                    }
                }
                Some("task_started") => {
                    if let Some((pending, notification_turn)) = self.background.task_started(record)
                    {
                        decoded.events.push(Native::BackgroundChanged {
                            pending,
                            notification_turn,
                        });
                    }
                }
                Some("task_notification") => {
                    if let Some((pending, notification_turn)) =
                        self.background.task_notification(record)
                    {
                        decoded.events.push(Native::BackgroundChanged {
                            pending,
                            notification_turn,
                        });
                    }
                }
                _ => {}
            },
            Some("command_lifecycle") => {
                if let (Some(uuid), Some(state)) =
                    (text(record, "command_uuid"), text(record, "state"))
                {
                    match state {
                        "queued" => {
                            if let Some(op) = self.steers.get(uuid).copied() {
                                decoded.events.push(Native::Response {
                                    op,
                                    result: Ok(NativeReply::default()),
                                });
                            }
                        }
                        "started" => {
                            if let Some(op) = self.steers.remove(uuid) {
                                decoded.events.push(Native::SteerConsumed { op });
                            }
                        }
                        "cancelled" | "discarded" => {
                            if let Some(op) = self.steers.remove(uuid) {
                                decoded.events.push(Native::SteerCancelled { op });
                            }
                        }
                        "completed" => {
                            self.steers.remove(uuid);
                        }
                        _ => {}
                    }
                }
            }
            Some("result") => {
                for key in ["user_message_uuid", "user_message_uuids"] {
                    if let Some(value) = record.get(key) {
                        let uuids: Vec<&str> = match value {
                            Value::String(uuid) => vec![uuid.as_str()],
                            Value::Array(values) => {
                                values.iter().filter_map(Value::as_str).collect()
                            }
                            _ => Vec::new(),
                        };
                        for uuid in uuids {
                            if let Some(op) = self.steers.remove(uuid) {
                                decoded.events.push(Native::SteerConsumed { op });
                            }
                        }
                    }
                }
                if let Some(usage) = claude_usage(record) {
                    decoded.events.push(Native::Note {
                        text: None,
                        usage: Some(usage),
                    });
                }
                let interrupted = text(record, "terminal_reason")
                    .is_some_and(|reason| reason.starts_with("aborted"));
                // Batched background-task notifications emit one empty result per queued
                // completion before the final result that actually carries the turn. Only
                // the final result ends the native turn.
                let task_notification_origin =
                    record.get("origin").and_then(|origin| text(origin, "kind"))
                        == Some("task-notification");
                let num_turns = record.get("num_turns").and_then(Value::as_u64);
                let empty_notification_result = task_notification_origin && num_turns == Some(0);
                if task_notification_origin && !empty_notification_result {
                    self.background.notification_answered();
                }
                if !empty_notification_result {
                    decoded.events.push(Native::Settled { interrupted });
                }
            }
            // An assistant record is the first real execution evidence when the Harness
            // produces output before any other native boundary; it opens the Round.
            Some("assistant") => {
                if let Some(text) = assistant_text(record) {
                    decoded.events.push(Native::Note {
                        text: Some(text),
                        usage: None,
                    });
                }
                decoded.events.push(Native::Observed);
            }
            Some("user") => {
                if record.get("isReplay").and_then(Value::as_bool) == Some(true) {
                    if let Some(uuid) = text(record, "uuid") {
                        if let Some(op) = self.steers.remove(uuid) {
                            decoded.events.push(Native::SteerConsumed { op });
                        }
                    }
                }
            }
            Some("control_response") => {
                if let Some(response) = record.get("response") {
                    if let Some(request_id) = text(response, "request_id") {
                        if let Some(op) = self.pending_interrupts.remove(request_id) {
                            if text(response, "subtype") != Some("success") {
                                let error = text(response, "error")
                                    .unwrap_or("interrupt control request failed")
                                    .to_owned();
                                decoded.events.push(Native::Response {
                                    op,
                                    result: Err(error),
                                });
                            } else {
                                let result = self.apply_interrupt_receipt(response, &mut decoded);
                                decoded.events.push(Native::Response { op, result });
                            }
                        }
                    }
                }
            }
            Some("control_request") => {
                // A CLI-initiated request (for example a permission prompt) is answered with
                // an explicit error so the Harness never waits for a user that is not there.
                if let Some(request_id) = text(record, "request_id") {
                    decoded.replies.push(line(&json!({
                        "type": "control_response",
                        "response": {
                            "subtype": "error",
                            "request_id": request_id,
                            "error": "Myrlet does not answer native control requests",
                        },
                    })));
                }
            }
            _ => {}
        }
        decoded
    }
}

impl Codec {
    /// Validate a successful interrupt receipt and withdraw only when it proves every
    /// tracked queued steer was cancelled or was already consumed (removed from `steers`).
    fn apply_interrupt_receipt(
        &mut self,
        response: &Value,
        decoded: &mut Decoded,
    ) -> Result<NativeReply, String> {
        let receipt = response
            .get("response")
            .and_then(Value::as_object)
            .ok_or_else(|| "interrupt receipt is missing".to_owned())?;
        let still_queued = receipt
            .get("still_queued")
            .and_then(Value::as_array)
            .ok_or_else(|| "interrupt receipt has no still_queued array".to_owned())?;
        let still_queued: Vec<&str> = still_queued
            .iter()
            .map(Value::as_str)
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| "interrupt receipt still_queued is not a string array".to_owned())?;
        let cancelled = match receipt.get("cancelled") {
            None => Vec::new(),
            Some(value) => value
                .as_array()
                .ok_or_else(|| "interrupt receipt cancelled is not an array".to_owned())?
                .iter()
                .map(Value::as_str)
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| "interrupt receipt cancelled is not a string array".to_owned())?,
        };
        if !still_queued.is_empty() {
            return Err("interrupt receipt did not withdraw queued input".to_owned());
        }
        if let Some(missing) = self
            .steers
            .keys()
            .find(|uuid| !cancelled.contains(&uuid.as_str()))
        {
            return Err(format!(
                "interrupt receipt did not account for queued steer {missing}"
            ));
        }
        for uuid in cancelled {
            if let Some(op) = self.steers.remove(uuid) {
                decoded.events.push(Native::SteerCancelled { op });
            }
        }
        Ok(NativeReply::default())
    }
}

fn assistant_text(record: &Value) -> Option<String> {
    let blocks = record.get("message")?.get("content")?.as_array()?;
    let mut text = String::new();
    for block in blocks {
        if block.get("type").and_then(Value::as_str) == Some("text") {
            if let Some(part) = block.get("text").and_then(Value::as_str) {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(part);
            }
        }
    }
    (!text.trim().is_empty()).then_some(text)
}

fn claude_usage(record: &Value) -> Option<protocol::Usage> {
    let usage = record.get("usage")?.as_object()?;
    let turn = protocol::Usage {
        input_tokens: json_u64(usage, "input_tokens"),
        output_tokens: json_u64(usage, "output_tokens"),
        cache_read_tokens: json_u64(usage, "cache_read_input_tokens"),
        cache_write_tokens: json_u64(usage, "cache_creation_input_tokens"),
        reasoning_tokens: None,
    };
    (turn != protocol::Usage::default()).then_some(turn)
}

fn json_u64(obj: &serde_json::Map<String, Value>, key: &str) -> Option<u64> {
    obj.get(key).and_then(Value::as_u64)
}

#[cfg(test)]
mod tests;
