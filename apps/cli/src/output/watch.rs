//! The one decision line a blocking `watch` prints.

use std::io::{self, Write};

use protocol::{InboxMessage, MessageSenderKind, SpaceId, TaskId, TaskState, WorkerId};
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
    Attention,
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
            Self::Attention => "attention",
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

/// One Space Chat message observed to explicitly mention `@owner` or `@admin`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchChatMention {
    pub id: String,
    pub space_id: SpaceId,
    pub sender_kind: MessageSenderKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_worker_id: Option<WorkerId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    pub mentions: Vec<String>,
    pub in_inbox: bool,
    pub created_at_ms: i64,
}

impl From<protocol::SpaceMessage> for WatchChatMention {
    fn from(message: protocol::SpaceMessage) -> Self {
        Self {
            id: message.id,
            space_id: message.space_id,
            sender_kind: message.sender_kind,
            sender_worker_id: message.sender_worker_id,
            task_id: message.task_id,
            mentions: message.mentions,
            in_inbox: message.in_inbox,
            created_at_ms: message.created_at_ms,
        }
    }
}

/// The kind of Worker attention event an attention wait observed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchWorkerEventKind {
    Offline,
    PendingApproval,
}

impl WatchWorkerEventKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Offline => "offline",
            Self::PendingApproval => "pending_approval",
        }
    }
}

/// One Worker connectivity or approval event observed by an attention wait.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchWorkerEvent {
    pub worker_id: WorkerId,
    pub event: WatchWorkerEventKind,
}

impl WatchWorkerEvent {
    pub fn new(worker_id: WorkerId, event: WatchWorkerEventKind) -> Self {
        Self { worker_id, event }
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
    /// Space Chat messages that explicitly mention `@owner` or `@admin`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chat_mentions: Vec<WatchChatMention>,
    /// Worker connectivity or approval events observed by an attention wake.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workers: Vec<WatchWorkerEvent>,
    /// Cursor of the newest Inbox message in this decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_cursor: Option<String>,
    /// Why the condition can no longer occur; present only for `unavailable`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Last Hub stream position observed by a `--after-event` resume wait.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_seq: Option<u64>,
    /// Hub stream epoch carried by the last observed event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epoch_id: Option<String>,
    /// Whether the resumed stream reported that incremental replay was unavailable.
    #[serde(default, skip_serializing_if = "is_false")]
    pub resync_required: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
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
            chat_mentions: Vec::new(),
            workers: Vec::new(),
            inbox_cursor: None,
            reason: None,
            event_seq: None,
            epoch_id: None,
            resync_required: false,
        }
    }

    /// A wait that matched one or more new Inbox messages.
    pub fn matched_inbox(messages: Vec<WatchInboxMessage>, inbox_cursor: Option<String>) -> Self {
        Self {
            outcome: WatchOutcome::Inbox,
            terminal: Vec::new(),
            remaining: Vec::new(),
            messages,
            chat_mentions: Vec::new(),
            workers: Vec::new(),
            inbox_cursor,
            reason: None,
            event_seq: None,
            epoch_id: None,
            resync_required: false,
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
            chat_mentions: Vec::new(),
            workers: Vec::new(),
            inbox_cursor,
            reason: None,
            event_seq: None,
            epoch_id: None,
            resync_required: false,
        }
    }

    /// A high-signal attention wait that matched one or more Owner attention signals.
    pub fn matched_attention(
        terminal: Vec<WatchTerminal>,
        messages: Vec<WatchInboxMessage>,
        inbox_cursor: Option<String>,
        chat_mentions: Vec<WatchChatMention>,
        workers: Vec<WatchWorkerEvent>,
    ) -> Self {
        Self {
            outcome: WatchOutcome::Attention,
            terminal,
            remaining: Vec::new(),
            messages,
            chat_mentions,
            workers,
            inbox_cursor,
            reason: None,
            event_seq: None,
            epoch_id: None,
            resync_required: false,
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
            chat_mentions: Vec::new(),
            workers: Vec::new(),
            inbox_cursor: None,
            reason: Some(reason),
            event_seq: None,
            epoch_id: None,
            resync_required: false,
        }
    }

    /// A wait that reached its explicit `--timeout` with outstanding targets.
    pub fn timeout(remaining: Vec<String>) -> Self {
        Self {
            outcome: WatchOutcome::Timeout,
            terminal: Vec::new(),
            remaining,
            messages: Vec::new(),
            chat_mentions: Vec::new(),
            workers: Vec::new(),
            inbox_cursor: None,
            reason: None,
            event_seq: None,
            epoch_id: None,
            resync_required: false,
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
    if !decision.chat_mentions.is_empty() {
        let mentions = decision
            .chat_mentions
            .iter()
            .map(|mention| {
                format!(
                    "{} space {} at {}",
                    sanitize_terminal(&mention.id),
                    sanitize_terminal(mention.space_id.as_str()),
                    mention.created_at_ms
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(out, "chatMentions: {mentions}")?;
    }
    if !decision.workers.is_empty() {
        let workers = decision
            .workers
            .iter()
            .map(|event| {
                format!(
                    "{} {}",
                    sanitize_terminal(event.worker_id.as_str()),
                    event.event.as_str()
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(out, "workers: {workers}")?;
    }
    if let Some(cursor) = &decision.inbox_cursor {
        writeln!(out, "inboxCursor: {}", sanitize_terminal(cursor))?;
    }
    if let Some(reason) = &decision.reason {
        writeln!(out, "reason: {}", sanitize_terminal(reason))?;
    }
    if let Some(sequence) = decision.event_seq {
        writeln!(out, "eventSeq: {sequence}")?;
    }
    if let Some(epoch) = &decision.epoch_id {
        writeln!(out, "epochId: {}", sanitize_terminal(epoch))?;
    }
    if decision.resync_required {
        writeln!(out, "resyncRequired: true")?;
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
