//! Codex `app-server` JSON-RPC 2.0 events.
//!
//! The app-server writes one JSON-RPC object per line. `thread/start` or `thread/resume`
//! responses identify the session and model; `turn/started` and `turn/completed` delimit a turn.
//! Item observations pair by `item.id`: `userMessage` (every genuine user input except the
//! echoed startup prompt), `agentMessage`, `reasoning`, `commandExecution`, `fileChange`,
//! `mcpToolCall`, `webSearch` and `error` map to their typed rows. A nonzero command exit stays
//! on that command, and a failed or interrupted turn emits an error observation.
//!
//! JSON-RPC responses to our own requests and server-to-client requests are protocol, not
//! Activity: they produce no timeline item and are not counted as `unknown`. The only facts
//! read from a response are the thread identity (`thread/start`, `thread/resume`).
//!
//! The session is the thread the `thread/start` or `thread/resume` reply opened (or, before
//! any reply, the first thread observed). Notifications of other threads — nested agents run
//! on their own — never change run facts, usage or the timeline, mirroring the native codec.
//!
//! Usage comes from `thread/tokenUsage/updated.tokenUsage.last` only: `last` is this model
//! call, while `total` is cumulative for the whole thread (a resumed thread's first `total`
//! already includes history). Successive `last` values are summed across turns. Only updates
//! for a turn this stream started or completed count: `thread/resume` re-announces the
//! resumed thread's latest usage under an earlier Task's turn, which is not this Task's usage.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use protocol as p;

use crate::activity::{
    error_event, lifecycle_event, string_field, u64_field, ActivityEvent, RunEndOutcome, RunFacts,
    Usage,
};

mod items;

pub struct CodexParser {
    /// This execution's thread, pinned at its first observation.
    thread_id: Option<String>,
    started: HashMap<String, ActivityEvent>,
    /// Genuine user-input items seen, to exclude the echoed startup prompt.
    user_messages: u64,
    /// Item ids whose startup-prompt projection is suppressed (start and completion).
    suppressed_items: HashSet<String>,
    /// User-message item ids observed, so each snapshot is projected exactly once.
    seen_user_items: HashSet<String>,
    session_started: bool,
    unknown: HashMap<String, u64>,
    unknown_seen: HashMap<String, u64>,
    /// Turn ids started (`turn/start` reply, `turn/started`) or completed in this stream.
    turns: HashMap<String, u32>,
    round: u32,
    /// A turn is open (started and not yet completed); an open final turn leaves the run
    /// outcome unknown instead of inheriting an earlier turn's.
    turn_open: bool,
    /// Resumed from a saved checkpoint. Turn ids observed before the restart are no longer in
    /// `turns`; only the persisted current turn is restored. Turn-scoped observations naming
    /// any other unknown turn therefore belong to an earlier Round and are omitted (the raw
    /// archive still retains them) instead of contaminating the current Round.
    restored: bool,
}

impl CodexParser {
    pub(crate) fn new() -> Self {
        Self {
            thread_id: None,
            started: HashMap::new(),
            user_messages: 0,
            suppressed_items: HashSet::new(),
            seen_user_items: HashSet::new(),
            session_started: false,
            unknown: HashMap::new(),
            unknown_seen: HashMap::new(),
            turns: HashMap::new(),
            round: 0,
            turn_open: false,
            restored: false,
        }
    }

    /// Resume attribution at the Round that is still open after a restart.
    ///
    /// The persisted current turn (`RunFacts::turn_id`) is mapped to this same Round on the
    /// first observation, so late updates for it stay in the open Round while any other turn
    /// id seen before the restart stays unattributable. Counters are not reset.
    pub(crate) fn restore_round(&mut self, number: u32) {
        self.round = number;
        self.restored = true;
    }

    /// A late update from a different Turn in this Round still contributes Usage.
    /// Observations from settled Rounds never mutate the current output or counters.
    pub(crate) fn begin_round(&mut self, number: u32) {
        self.round = number;
    }

    pub(crate) fn push(
        &mut self,
        value: &Value,
        facts: &mut RunFacts,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some(obj) = value.as_object() else {
            return;
        };
        if self.thread_id.is_none() {
            self.thread_id.clone_from(&facts.session_id);
            if let Some(turn) = &facts.turn_id {
                self.turns.entry(turn.clone()).or_insert(self.round);
            }
        }
        // A JSON-RPC response has `id` and `result`/`error`. A server-to-client request also
        // has an `id` but carries a `method` and no `result`; both are protocol, never
        // Activity. Only a response can supply run facts (the thread identity).
        let is_response =
            obj.contains_key("id") && (obj.contains_key("result") || obj.contains_key("error"));
        if is_response {
            self.push_response(obj, facts);
        } else if obj.contains_key("method") && obj.contains_key("id") {
            // Server-to-client request (for example a pending approval): protocol only.
        } else if obj.contains_key("method") {
            self.push_notification(obj, facts, out);
        }
    }

    /// Read the session/model facts a `thread/start` or `thread/resume` reply carries. Both
    /// return `{ thread: { id, model, ... }, model }`; the thread identity wins.
    fn push_response(&mut self, obj: &Map<String, Value>, facts: &mut RunFacts) {
        if obj.get("error").is_some() {
            return;
        }
        let Some(result) = obj.get("result").and_then(Value::as_object) else {
            return;
        };
        // A `turn/start` reply names the turn this execution started. Treat the acceptance as
        // an open turn immediately: a stream cut between this reply and `turn/started` must
        // not inherit the previous turn's outcome.
        let started_turn = result
            .get("turn")
            .and_then(Value::as_object)
            .and_then(|turn| string_field(turn, "id"))
            .is_some();
        if let Some(id) = result
            .get("turn")
            .and_then(Value::as_object)
            .and_then(|turn| string_field(turn, "id"))
        {
            if self.turns.contains_key(id) {
                return;
            }
        }
        self.note_turn(result, facts);
        if started_turn {
            self.turn_open = true;
            facts.end_outcome = None;
        }
        let Some(thread) = result.get("thread").and_then(Value::as_object) else {
            return;
        };
        let Some(id) = string_field(thread, "id") else {
            return;
        };
        if !self.pin(id, facts) {
            return;
        }
        let thread = Some(thread);
        let model = thread
            .and_then(|thread| string_field(thread, "model"))
            .or_else(|| string_field(result, "model"));
        if let Some(model) = model {
            facts.model = Some(model.to_owned());
        }
    }

    fn push_notification(
        &mut self,
        obj: &Map<String, Value>,
        facts: &mut RunFacts,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some(method) = string_field(obj, "method") else {
            return;
        };
        let params = obj.get("params").and_then(Value::as_object);
        let addressed = params.and_then(|params| string_field(params, "threadId"));
        if addressed.is_some_and(|thread| !self.is_own(thread)) {
            return; // another thread's turn, item or usage
        }
        // A delayed item or usage notification for an earlier Turn must never be
        // folded into the current Round. Missing IDs stay ungrouped.
        let turn_id = params.and_then(|p| {
            string_field(p, "turnId").or_else(|| {
                p.get("turn")
                    .and_then(Value::as_object)
                    .and_then(|t| string_field(t, "id"))
            })
        });
        if let Some(id) = turn_id {
            if self.turns.get(id).is_some_and(|round| *round != self.round) {
                return;
            }
            // After a restart, only the persisted current turn is known. A turn-scoped
            // observation for any other turn names work from an earlier Round: leave it to
            // the raw archive rather than attribute it to the open Round. A `turn/started`
            // for a new turn is not turn-scoped filtering: it registers that turn below.
            if self.restored && !self.turns.contains_key(id) && is_turn_scoped(method) {
                return;
            }
        }
        let before = out.len();
        match method {
            "thread/started" | "thread/resume" => {
                if let Some(thread) = params
                    .and_then(|params| params.get("thread"))
                    .and_then(Value::as_object)
                {
                    if let Some(id) = string_field(thread, "id") {
                        if !self.pin(id, facts) {
                            return; // a nested agent's thread
                        }
                    }
                    if let Some(model) = string_field(thread, "model") {
                        facts.model = Some(model.to_owned());
                    }
                }
                if !self.session_started {
                    self.session_started = true;
                    out.push(lifecycle_event(
                        p::LifecycleScope::Session,
                        p::LifecyclePhase::Start,
                    ));
                }
            }
            "turn/started" => {
                if let Some(params) = params {
                    self.note_turn(params, facts);
                }
                // A new turn voids the previous turn's outcome until its own completion.
                self.turn_open = true;
                facts.end_outcome = None;
                out.push(lifecycle_event(
                    p::LifecycleScope::Turn,
                    p::LifecyclePhase::Start,
                ));
            }
            "turn/completed" => {
                if let Some(params) = params {
                    self.note_turn(params, facts);
                }
                self.turn_open = false;
                if let Some(turn) = params
                    .and_then(|params| params.get("turn"))
                    .and_then(Value::as_object)
                {
                    self.push_turn_outcome(turn, out);
                    facts.end_outcome = classify_turn(turn);
                }
                out.push(lifecycle_event(
                    p::LifecycleScope::Turn,
                    p::LifecyclePhase::End,
                ));
            }
            "item/started" => {
                if let Some(item) = params.and_then(|params| params.get("item")) {
                    self.push_item(item, false, out);
                }
            }
            "item/completed" => {
                if let Some(item) = params.and_then(|params| params.get("item")) {
                    self.push_item(item, true, out);
                }
            }
            "thread/tokenUsage/updated" => self.apply_usage(params, facts),
            // Live agent-message deltas only refine an item already opened by `item/started`.
            "item/agentMessage/delta" => {
                if let Some(params) = params {
                    if let Some(item_id) = string_field(params, "itemId") {
                        let delta = string_field(params, "delta").unwrap_or_default();
                        self.append_agent_delta(item_id, delta, out);
                    }
                }
            }
            "error" => {
                if let Some(params) = params {
                    if let Some(error) = params.get("error").and_then(Value::as_object) {
                        out.push(error_event(error_text(error)));
                    } else {
                        out.push(error_event("the Harness reported an error".to_owned()));
                    }
                }
            }
            // Protocol and environment notices with no Activity kind: the connection status,
            // MCP startup, rate limits, warnings and item-level deltas for tools whose final
            // item already carries the result.
            other if is_ignored_notification(other) => {}
            "item/reasoning/summaryTextDelta"
            | "item/reasoning/summaryPartAdded"
            | "item/reasoning/textDelta" => {}
            other => self.unknown_type(other, None, out),
        }
        for event in &mut out[before..] {
            if let p::ActivityData::Lifecycle(lifecycle) = &event.data {
                event.source_type = Some(method.to_owned());
                event.source_id = match lifecycle.scope {
                    p::LifecycleScope::Turn => turn_id.map(str::to_owned),
                    p::LifecycleScope::Session => self.thread_id.clone(),
                    _ => None,
                };
            }
        }
    }

    /// Pin `id` as this execution's thread if none is yet; `true` when `id` is it.
    fn pin(&mut self, id: &str, facts: &mut RunFacts) -> bool {
        if self.thread_id.is_none() {
            self.thread_id = Some(id.to_owned());
            facts.session_id = Some(id.to_owned());
        }
        self.is_own(id)
    }

    /// Whether `thread` is this execution's (any thread before one is pinned).
    fn is_own(&self, thread: &str) -> bool {
        self.thread_id.as_deref().is_none_or(|own| own == thread)
    }

    /// A failed or interrupted turn carries its reason; a completed one does not.
    fn push_turn_outcome(&mut self, turn: &Map<String, Value>, out: &mut Vec<ActivityEvent>) {
        match string_field(turn, "status") {
            Some("failed") | Some("interrupted") => {
                let detail = turn
                    .get("error")
                    .and_then(Value::as_object)
                    .map(error_text)
                    .unwrap_or_else(|| {
                        format!(
                            "the turn {}",
                            string_field(turn, "status").unwrap_or("did not complete")
                        )
                    });
                out.push(error_event(detail));
            }
            _ => {}
        }
    }

    /// Record the `turn.id` a reply or turn notification carries.
    fn note_turn(&mut self, carrier: &Map<String, Value>, facts: &mut RunFacts) {
        let id = carrier
            .get("turn")
            .and_then(Value::as_object)
            .and_then(|turn| string_field(turn, "id"));
        if let Some(id) = id {
            facts.turn_id = Some(id.to_owned());
            self.turns.insert(id.to_owned(), self.round);
        }
    }

    fn apply_usage(&mut self, params: Option<&Map<String, Value>>, facts: &mut RunFacts) {
        let Some(params) = params else {
            return;
        };
        // A resumed thread re-announces an earlier turn's usage; it is not this Task's.
        if string_field(params, "turnId")
            .is_some_and(|turn| self.turns.get(turn) != Some(&self.round))
        {
            return;
        }
        let token_usage = params.get("tokenUsage").and_then(Value::as_object);
        let Some(last) = token_usage
            .and_then(|token_usage| token_usage.get("last"))
            .and_then(Value::as_object)
        else {
            return;
        };
        let input = u64_field(last, "inputTokens");
        let cached = u64_field(last, "cachedInputTokens");
        let turn = Usage {
            // `inputTokens` always means non-cached input.
            input_tokens: input.map(|total| total.saturating_sub(cached.unwrap_or(0))),
            output_tokens: u64_field(last, "outputTokens"),
            cache_read_tokens: cached,
            cache_write_tokens: u64_field(last, "cacheWriteInputTokens"),
            reasoning_tokens: u64_field(last, "reasoningOutputTokens"),
        };
        facts.usage.accumulate(&turn);
    }

    fn unknown_type(&mut self, kind: &str, subtype: Option<&str>, out: &mut Vec<ActivityEvent>) {
        let key = format!("unk:{kind}:{}", subtype.unwrap_or("-"));
        let count = self.unknown.entry(key.clone()).or_insert(0);
        *count += 1;
        let mut event =
            ActivityEvent::new(p::ActivityData::Unknown(p::UnknownData { count: *count }));
        event.key = Some(key);
        event.source_type = Some(kind.to_owned());
        event.source_subtype = subtype.map(str::to_owned);
        out.push(event);
    }

    /// A turn still open at handling end proves no terminal behavior for the final turn, so
    /// any earlier turn's outcome must not stand.
    pub(crate) fn finish(&mut self, facts: &mut RunFacts) {
        if self.turn_open {
            facts.end_outcome = None;
        }
    }
}

/// The final-turn outcome from one `turn/completed` record.
///
/// `turn.status` is the authoritative turn state; a failed or interrupted turn carries its
/// reason in `turn.error`, which stays in the Activity error item.
fn classify_turn(turn: &Map<String, Value>) -> Option<RunEndOutcome> {
    match string_field(turn, "status") {
        Some("completed") => Some(RunEndOutcome::Completed),
        Some("failed") => Some(RunEndOutcome::Failed),
        Some("interrupted") => Some(RunEndOutcome::Interrupted),
        Some(reason) => {
            tracing::warn!(reason, "unrecognized Codex turn.completed status");
            None
        }
        None => None,
    }
}

/// Notifications whose payload belongs to one native turn. After a restart an unknown turn
/// id can only name work from a Round this stream no longer attributes.
fn is_turn_scoped(method: &str) -> bool {
    matches!(
        method,
        "item/started"
            | "item/completed"
            | "item/agentMessage/delta"
            | "thread/tokenUsage/updated"
            | "turn/completed"
            | "error"
    )
}

/// Connection, environment and protocol notices that carry no Activity kind.
fn is_ignored_notification(method: &str) -> bool {
    matches!(
        method,
        "thread/status/changed"
            | "thread/started"
            | "account/rateLimits/updated"
            | "warning"
            | "configWarning"
            | "deprecationNotice"
            | "mcpServer/startupStatus/updated"
            | "remoteControl/status/changed"
            | "item/commandExecution/outputDelta"
            | "item/fileChange/outputDelta"
            | "item/fileChange/patchUpdated"
            | "item/mcpToolCall/progress"
            | "item/plan/delta"
            | "turn/diff/updated"
            | "turn/plan/updated"
            | "serverRequest/resolved"
    )
}

fn error_text(obj: &Map<String, Value>) -> String {
    string_field(obj, "message")
        .map(str::to_owned)
        .or_else(|| obj.get("error").and_then(Value::as_str).map(str::to_owned))
        .or_else(|| {
            obj.get("error")
                .and_then(Value::as_object)
                .and_then(|error| string_field(error, "message"))
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "the Harness reported an error".to_owned())
}
