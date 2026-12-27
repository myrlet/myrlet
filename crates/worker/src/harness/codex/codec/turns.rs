//! Turn ownership, stale-event fencing and parent-only observations.

use serde_json::Value;

use super::{start_turn_id, turn_id, Codec, SETTLED_TURNS};
use crate::activity::u64_field;
use crate::harness::codec::{text, Decoded};
use crate::harness::state::Native;

impl Codec {
    /// Adopt `turn` as the active native turn, or refuse stale/duplicate evidence.
    ///
    /// A turn whose request sequence is not newer than the highest settled sequence can never
    /// become active again, however late its response arrives: the lifetime monotone sequence
    /// — not a bounded id window — fences delayed starts. A different turn already holding
    /// control is not displaced by a late record either.
    pub(super) fn adopt(&mut self, turn: &str, seq: u64) -> bool {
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

    pub(super) fn notification_event(
        &mut self,
        method: &str,
        record: &Value,
        decoded: &mut Decoded,
    ) {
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
                if let Some(turn) = start_turn_id(params) {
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

/// The terminal status of a `turn/completed` notification's turn, e.g. `"interrupted"`.
fn turn_status(params: &Value) -> Option<&str> {
    params.get("turn").and_then(|turn| text(turn, "status"))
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
    let cached = u64_field(last, "cachedInputTokens");
    let input =
        u64_field(last, "inputTokens").map(|total| total.saturating_sub(cached.unwrap_or(0)));
    let turn = protocol::Usage {
        input_tokens: input,
        output_tokens: u64_field(last, "outputTokens"),
        cache_read_tokens: cached,
        cache_write_tokens: u64_field(last, "cacheWriteInputTokens"),
        reasoning_tokens: u64_field(last, "reasoningOutputTokens"),
    };
    (turn != protocol::Usage::default()).then_some(turn)
}
