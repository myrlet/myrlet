//! Claude Code bidirectional Stream JSON (`claude -p --input-format stream-json
//! --output-format stream-json`): user messages on stdin; `result` ends each turn.
//! CLI-initiated `control_request`s are declined because no user is present.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::activity::u64_field;
use crate::harness::codec::{line, round_note, text, Decoded};
use crate::harness::state::{is_recent_steer_correlation, Command, Native, NativeReply, Op};

use super::activity::is_empty_task_notification_result;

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
    /// Explicitly identified Agent/Subagent tasks for the settlement gate.
    children: ChildAgents,
}

/// Claude Code reports task activity through an authoritative live-set snapshot plus
/// per-task start/update/notification events. Only explicit `local_agent` tasks are child
/// agents; ordinary `local_bash` shells, servers and monitoring tasks never gate settlement.
#[derive(Debug, Default)]
struct ChildAgents {
    /// Last `background_tasks_changed` snapshot of active child-agent ids, authoritative
    /// once received. Per-task edges never rewrite it after a snapshot has arrived.
    snapshot: Option<BTreeSet<String>>,
    /// Child agents active before any snapshot, used only as pre-snapshot fallback.
    active: BTreeSet<String>,
    /// Local-agent task ids observed as foreground; their events never gate settlement.
    foreground: HashSet<String>,
}

/// History-derived Claude protocol state persisted at a Round boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::harness) struct RecoveryState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    snapshot: Option<BTreeSet<String>>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    active: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    foreground: BTreeSet<String>,
}

impl ChildAgents {
    fn pending(&self) -> usize {
        match &self.snapshot {
            Some(snapshot) => snapshot.len(),
            None => self.active.len(),
        }
    }

    fn changed(&self, before: usize) -> Option<usize> {
        let now = self.pending();
        (now != before).then_some(now)
    }

    fn is_agent_task(record: &Value) -> bool {
        text(record, "task_type") == Some("local_agent")
    }

    fn snapshot(&mut self, record: &Value) -> Option<usize> {
        let before = self.pending();
        let tasks = record.get("tasks")?.as_array()?;
        let ids: BTreeSet<String> = tasks
            .iter()
            .filter(|task| Self::is_agent_task(task))
            .filter_map(|task| text(task, "task_id").map(str::to_owned))
            .filter(|id| !self.foreground.contains(id))
            .collect();
        self.active.clear();
        self.snapshot = Some(ids);
        self.changed(before)
    }

    fn task_started(&mut self, record: &Value) -> Option<usize> {
        let before = self.pending();
        let id = text(record, "task_id")?;
        match record.get("is_backgrounded").and_then(Value::as_bool) {
            Some(true) => {
                self.foreground.remove(id);
                // Pre-snapshot fallback only: a delayed edge must not overwrite a newer
                // authoritative live-set snapshot or resurrect an already-finished task.
                if self.snapshot.is_none() && Self::is_agent_task(record) {
                    self.active.insert(id.to_owned());
                }
            }
            Some(false) if Self::is_agent_task(record) => {
                self.foreground.insert(id.to_owned());
            }
            _ => {}
        }
        self.changed(before)
    }

    fn task_updated(&mut self, record: &Value) -> Option<usize> {
        let before = self.pending();
        let id = text(record, "task_id")?;
        let backgrounded = record
            .get("patch")
            .and_then(|patch| patch.get("is_backgrounded"))
            .and_then(Value::as_bool)?;
        if !backgrounded || !self.foreground.remove(id) {
            return None;
        }
        // Pre-snapshot fallback only: an authoritative live set, once received, owns
        // membership. The next snapshot includes the moved child because it is no longer
        // filtered out as foreground.
        if self.snapshot.is_none() {
            self.active.insert(id.to_owned());
        }
        self.changed(before)
    }

    fn task_notification(&mut self, record: &Value) -> Option<usize> {
        let before = self.pending();
        let id = text(record, "task_id")?;
        if self.foreground.remove(id) {
            return None;
        }
        // A generic background-task notification never creates a settlement obligation.
        // Before a snapshot it may conclude an already tracked child agent; after a snapshot
        // only the next authoritative snapshot updates membership.
        if self.snapshot.is_none() {
            self.active.remove(id);
        }
        self.changed(before)
    }
}

impl Codec {
    pub(in crate::harness) fn recovery_state(&self) -> RecoveryState {
        RecoveryState {
            snapshot: self.children.snapshot.clone(),
            active: self.children.active.clone(),
            foreground: self.children.foreground.iter().cloned().collect(),
        }
    }

    pub(in crate::harness) fn from_recovery(state: RecoveryState) -> Self {
        Self {
            children: ChildAgents {
                snapshot: state.snapshot,
                active: state.active,
                foreground: state.foreground.into_iter().collect(),
            },
            ..Self::default()
        }
    }

    /// Frame a protocol-neutral command. Running steers are ordinary stream-json user
    /// messages with an explicit `priority: "next"` and a UUID for consumption/lifecycle
    /// correlation; interrupts are native control requests with `cancel_queued: true`.
    pub fn encode(&mut self, op: Op, command: &Command) -> Option<Vec<u8>> {
        let bytes = match command {
            Command::Prompt(message) => line(&json!({
                "type": "user",
                "message": {"role": "user", "content": message},
                "parent_tool_use_id": null,
            })),
            Command::Steer(message) => {
                let uuid = Uuid::new_v4().to_string();
                self.steers.insert(uuid.clone(), op);
                line(&json!({
                    "type": "user",
                    "uuid": uuid,
                    "priority": "next",
                    "message": {"role": "user", "content": message},
                    "parent_tool_use_id": null,
                }))
            }
            Command::Interrupt => {
                let request_id = format!("myrlet-interrupt-{op}");
                self.pending_interrupts.insert(request_id.clone(), op);
                line(&json!({
                    "type": "control_request",
                    "request_id": request_id,
                    "request": {"subtype": "interrupt", "cancel_queued": true},
                }))
            }
            Command::ClearQueue => return None,
        };
        self.steers
            .retain(|_, steer_op| is_recent_steer_correlation(*steer_op, op));
        Some(bytes)
    }

    pub(in crate::harness) fn round_settled(&mut self) {
        self.steers.clear();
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
                subtype => {
                    let changed = match subtype {
                        Some("background_tasks_changed") => self.children.snapshot(record),
                        Some("task_started") => self.children.task_started(record),
                        Some("task_updated") => self.children.task_updated(record),
                        Some("task_notification") => self.children.task_notification(record),
                        _ => None,
                    };
                    if let Some(active) = changed {
                        decoded.events.push(Native::ChildAgentsChanged { active });
                    }
                }
            },
            Some("command_lifecycle") => decoded.events.extend(self.command_lifecycle(record)),
            Some("result") => {
                for key in ["user_message_uuid", "user_message_uuids"] {
                    let Some(value) = record.get(key) else {
                        continue;
                    };
                    let values = match value {
                        Value::Array(values) => values.as_slice(),
                        _ => std::slice::from_ref(value),
                    };
                    for uuid in values.iter().filter_map(Value::as_str) {
                        if let Some(op) = self.steers.remove(uuid) {
                            decoded.events.push(Native::SteerConsumed { op });
                        }
                    }
                }
                let result = text(record, "result")
                    .filter(|text| !text.trim().is_empty())
                    .map(str::to_owned);
                let usage = claude_usage(record);
                if let Some(note) = round_note(result, usage) {
                    decoded.events.push(note);
                }
                let interrupted = text(record, "terminal_reason")
                    .is_some_and(|reason| reason.starts_with("aborted"));
                // Batched background-task notifications emit one empty result per queued
                // completion before the final result that actually carries the foreground
                // turn. The empty result is not a native foreground-turn completion signal.
                let empty_notification_result = record
                    .as_object()
                    .is_some_and(is_empty_task_notification_result);
                if !empty_notification_result {
                    decoded.events.push(Native::Settled { interrupted });
                }
            }
            // An assistant record is the first real execution evidence when the Harness
            // produces output before any other native boundary; it opens the Round.
            Some("assistant") => {
                // Assistant blocks are Activity, not the Round Result; the final native
                // `result.result` carried by the turn-ending result record owns that value.
                decoded.events.push(Native::Observed);
            }
            Some("user") if record.get("isReplay").and_then(Value::as_bool) == Some(true) => {
                if let Some(op) = text(record, "uuid").and_then(|uuid| self.steers.remove(uuid)) {
                    decoded.events.push(Native::SteerConsumed { op });
                }
            }
            Some("control_response") => {
                let Some(response) = record.get("response") else {
                    return decoded;
                };
                let Some(op) =
                    text(response, "request_id").and_then(|id| self.pending_interrupts.remove(id))
                else {
                    return decoded;
                };
                let result = if text(response, "subtype") == Some("success") {
                    self.apply_interrupt_receipt(response, &mut decoded)
                } else {
                    Err(text(response, "error")
                        .unwrap_or("interrupt control request failed")
                        .to_owned())
                };
                decoded.events.push(Native::Response { op, result });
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

    pub(in crate::harness) fn recover_queued(
        &mut self,
        record: &Value,
        next_op: &mut Op,
    ) -> Option<Native> {
        if text(record, "type")? != "command_lifecycle" || text(record, "state")? != "queued" {
            return None;
        }
        let uuid = text(record, "command_uuid")?;
        if self.steers.contains_key(uuid) {
            return None;
        }
        *next_op += 1;
        self.steers
            .retain(|_, op| is_recent_steer_correlation(*op, *next_op));
        self.steers.insert(uuid.to_owned(), *next_op);
        Some(Native::RecoveredSteer { op: *next_op })
    }

    fn command_lifecycle(&mut self, record: &Value) -> Option<Native> {
        let uuid = text(record, "command_uuid")?;
        match text(record, "state")? {
            "queued" => Some(Native::Response {
                op: *self.steers.get(uuid)?,
                result: Ok(NativeReply::default()),
            }),
            "started" => Some(Native::SteerConsumed {
                op: self.steers.remove(uuid)?,
            }),
            "cancelled" | "discarded" => Some(Native::SteerCancelled {
                op: self.steers.remove(uuid)?,
            }),
            "completed" => {
                self.steers.remove(uuid);
                None
            }
            _ => None,
        }
    }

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

fn claude_usage(record: &Value) -> Option<protocol::Usage> {
    let usage = record.get("usage")?.as_object()?;
    let turn = protocol::Usage {
        input_tokens: u64_field(usage, "input_tokens"),
        output_tokens: u64_field(usage, "output_tokens"),
        cache_read_tokens: u64_field(usage, "cache_read_input_tokens"),
        cache_write_tokens: u64_field(usage, "cache_creation_input_tokens"),
        reasoning_tokens: None,
    };
    (turn != protocol::Usage::default()).then_some(turn)
}

#[cfg(test)]
mod tests;
