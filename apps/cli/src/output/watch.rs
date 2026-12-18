//! The one decision line a blocking `watch` prints.

use std::io::{self, Write};

use protocol::{InboxMessage, TaskId, TaskState, WorkerId};
use serde::Serialize;

use super::{sanitize_terminal, to_json};

/// Whether a targeted wait ended on a matched condition, an impossible one, or its deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchOutcome {
    Terminal,
    Idle,
    Round,
    Inbox,
    Any,
    Unavailable,
    Timeout,
}

impl WatchOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Idle => "idle",
            Self::Round => "round",
            Self::Inbox => "inbox",
            Self::Any => "any",
            Self::Unavailable => "unavailable",
            Self::Timeout => "timeout",
        }
    }
}

/// One Task observed to have reached the requested condition.
///
/// A Task match carries its `kind`/`status` from [`TaskState`]; a Round match carries
/// `round` instead and no state.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchTerminal {
    pub id: String,
    #[serde(flatten)]
    pub condition: WatchCondition,
}

/// The condition a matched target reached.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum WatchCondition {
    /// A full or one-hop Task state, flattened as `kind`/`status`.
    Task(TaskState),
    /// A Round whose settlement was observed.
    Round { round: u32 },
}

impl WatchTerminal {
    /// A Task observed in one authoritative state.
    pub fn task(id: String, state: TaskState) -> Self {
        Self {
            id,
            condition: WatchCondition::Task(state),
        }
    }

    /// A Round observed settled.
    pub fn round(id: String, round: u32) -> Self {
        Self {
            id,
            condition: WatchCondition::Round { round },
        }
    }

    /// Human label describing what was observed.
    fn describe(&self) -> String {
        match &self.condition {
            WatchCondition::Task(state) => state.as_str().to_string(),
            WatchCondition::Round { round } => format!("round {round} settled"),
        }
    }
}

/// One Inbox message observed by an Inbox or combined wait, without its Markdown body.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchInboxMessage {
    pub id: String,
    pub sender_worker_id: WorkerId,
    pub task_id: TaskId,
    pub created_at_ms: i64,
}

impl From<InboxMessage> for WatchInboxMessage {
    fn from(message: InboxMessage) -> Self {
        Self {
            id: message.id,
            sender_worker_id: message.sender_worker_id,
            task_id: message.task_id,
            created_at_ms: message.created_at_ms,
        }
    }
}

/// The compact decision object a blocking `watch` emits on a match or timeout.
///
/// `terminal` holds only conditions confirmed by an authoritative Hub read; every other
/// requested ID, including one whose state could not be verified, stays in `remaining` in
/// argument order. `finished` is an observation, never a success verdict; `failed` records
/// abnormal termination.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchDecision {
    pub outcome: WatchOutcome,
    pub terminal: Vec<WatchTerminal>,
    pub remaining: Vec<String>,
    /// New Inbox messages observed on an Inbox or combined wake.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<WatchInboxMessage>,
    /// Cursor of the newest Inbox message in this decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_cursor: Option<String>,
    /// Why the condition can no longer occur; present only for `unavailable`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl WatchDecision {
    /// A wait that matched at least one target, with the condition that matched it.
    pub fn matched(terminal: Vec<WatchTerminal>, remaining: Vec<String>) -> Self {
        let outcome = match &terminal[0].condition {
            WatchCondition::Task(TaskState::Execution(protocol::TaskStatus::Idle)) => {
                WatchOutcome::Idle
            }
            WatchCondition::Task(_) => WatchOutcome::Terminal,
            WatchCondition::Round { .. } => WatchOutcome::Round,
        };
        Self {
            outcome,
            terminal,
            remaining,
            messages: Vec::new(),
            inbox_cursor: None,
            reason: None,
        }
    }

    /// A wait that matched one or more new Inbox messages.
    pub fn matched_inbox(messages: Vec<WatchInboxMessage>, inbox_cursor: Option<String>) -> Self {
        Self {
            outcome: WatchOutcome::Inbox,
            terminal: Vec::new(),
            remaining: Vec::new(),
            messages,
            inbox_cursor,
            reason: None,
        }
    }

    /// A combined wait that matched a fleet Round settlement, Inbox messages, or both.
    pub fn matched_any(
        terminal: Vec<WatchTerminal>,
        messages: Vec<WatchInboxMessage>,
        inbox_cursor: Option<String>,
    ) -> Self {
        Self {
            outcome: WatchOutcome::Any,
            terminal,
            remaining: Vec::new(),
            messages,
            inbox_cursor,
            reason: None,
        }
    }

    /// A wait whose requested condition can no longer occur (for example, an unsettled Round
    /// on a Task that is already terminal).
    pub fn unavailable(remaining: Vec<String>, reason: String) -> Self {
        Self {
            outcome: WatchOutcome::Unavailable,
            terminal: Vec::new(),
            remaining,
            messages: Vec::new(),
            inbox_cursor: None,
            reason: Some(reason),
        }
    }

    /// A wait that reached its explicit `--timeout` with outstanding targets.
    pub fn timeout(remaining: Vec<String>) -> Self {
        Self {
            outcome: WatchOutcome::Timeout,
            terminal: Vec::new(),
            remaining,
            messages: Vec::new(),
            inbox_cursor: None,
            reason: None,
        }
    }

    /// Attach the current Inbox cursor so the next wait can resume without a gap.
    pub fn with_inbox_cursor(mut self, inbox_cursor: Option<String>) -> Self {
        self.inbox_cursor = inbox_cursor;
        self
    }

    pub fn timed_out(&self) -> bool {
        self.outcome == WatchOutcome::Timeout
    }
}

/// Print the targeted decision as one JSON object, or as human `label: value` lines.
pub fn watch_decision<W: Write>(
    out: &mut W,
    decision: &WatchDecision,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        return to_json(out, decision);
    }
    writeln!(out, "outcome: {}", decision.outcome.as_str())?;
    let terminal = if decision.terminal.is_empty() {
        "none".to_string()
    } else {
        decision
            .terminal
            .iter()
            .map(|seen| format!("{} {}", sanitize_terminal(&seen.id), seen.describe()))
            .collect::<Vec<_>>()
            .join(", ")
    };
    writeln!(out, "terminal: {terminal}")?;
    if !decision.messages.is_empty() {
        let messages = decision
            .messages
            .iter()
            .map(|message| {
                format!(
                    "{} at {}",
                    sanitize_terminal(&message.id),
                    message.created_at_ms
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(out, "messages: {messages}")?;
    }
    if let Some(cursor) = &decision.inbox_cursor {
        writeln!(out, "inboxCursor: {}", sanitize_terminal(cursor))?;
    }
    if let Some(reason) = &decision.reason {
        writeln!(out, "reason: {}", sanitize_terminal(reason))?;
    }
    let remaining = if decision.remaining.is_empty() {
        "none".to_string()
    } else {
        decision
            .remaining
            .iter()
            .map(|id| sanitize_terminal(id))
            .collect::<Vec<_>>()
            .join(", ")
    };
    writeln!(out, "remaining: {remaining}")
}
