//! Shared Owner-attention watch DTOs and decision helpers.
//!
//! The CLI attention wait and the Hub Remote MCP tool share these wire types and
//! signal rules so both transports report the same Owner-facing observations.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::chat::{MessageSenderKind, SpaceMessage};
use crate::id::{SpaceId, TaskId, WorkerId};
use crate::inbox::{InboxDecision, InboxMessage};
use crate::snapshot::SnapshotWorker;
use crate::task::TaskStatus;
use crate::trust::WorkerApprovalStatus;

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
    pub fn as_str(self) -> &'static str {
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
/// A Task match carries its `status`; a Round match carries `round` instead and no state.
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
    /// A Task status, flattened as `status`.
    Task { status: TaskStatus },
    /// A Round whose settlement was observed.
    Round { round: u32 },
}

impl WatchTerminal {
    /// A Task observed in one authoritative status.
    pub fn task(id: String, status: TaskStatus) -> Self {
        Self {
            id,
            condition: WatchCondition::Task { status },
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
    pub fn describe(&self) -> String {
        match &self.condition {
            WatchCondition::Task { status } => status.as_str().to_string(),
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

impl From<SpaceMessage> for WatchChatMention {
    fn from(message: SpaceMessage) -> Self {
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchWorkerEventKind {
    Offline,
    PendingApproval,
}

impl WatchWorkerEventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Offline => "offline",
            Self::PendingApproval => "pending_approval",
        }
    }
}

/// One Worker connectivity or approval event observed by an attention wait.
#[derive(Debug, Clone, Serialize, Deserialize)]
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
    /// Opaque continuation for an attention scan that stopped at its fixed budget;
    /// pass it back to the next `myrlet_watch_attention` call to resume the same scan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation: Option<String>,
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
    fn empty(outcome: WatchOutcome) -> Self {
        Self {
            outcome,
            terminal: Vec::new(),
            remaining: Vec::new(),
            messages: Vec::new(),
            chat_mentions: Vec::new(),
            workers: Vec::new(),
            inbox_cursor: None,
            continuation: None,
            reason: None,
            event_seq: None,
            epoch_id: None,
            resync_required: false,
        }
    }

    /// A wait that matched at least one target, with the condition that matched it.
    pub fn matched(terminal: Vec<WatchTerminal>, remaining: Vec<String>) -> Self {
        let Some(first) = terminal.first() else {
            return Self::unavailable(remaining, "watch match had no targets".to_owned());
        };
        let outcome = match &first.condition {
            WatchCondition::Task {
                status: TaskStatus::Idle,
            } => WatchOutcome::Idle,
            WatchCondition::Task { .. } => WatchOutcome::Terminal,
            WatchCondition::Round { .. } => WatchOutcome::Round,
        };
        Self {
            terminal,
            remaining,
            ..Self::empty(outcome)
        }
    }

    /// A wait that matched one or more new Inbox messages.
    pub fn matched_inbox(messages: Vec<WatchInboxMessage>, inbox_cursor: Option<String>) -> Self {
        Self {
            messages,
            inbox_cursor,
            ..Self::empty(WatchOutcome::Inbox)
        }
    }

    /// A combined wait that matched a fleet Round settlement, Inbox messages, or both.
    pub fn matched_any(
        terminal: Vec<WatchTerminal>,
        messages: Vec<WatchInboxMessage>,
        inbox_cursor: Option<String>,
    ) -> Self {
        Self {
            terminal,
            messages,
            inbox_cursor,
            ..Self::empty(WatchOutcome::Any)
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
            terminal,
            messages,
            chat_mentions,
            workers,
            inbox_cursor,
            ..Self::empty(WatchOutcome::Attention)
        }
    }

    /// A wait whose requested condition can no longer occur (for example, an unsettled Round
    /// on a Task that is already terminal).
    pub fn unavailable(remaining: Vec<String>, reason: String) -> Self {
        Self {
            remaining,
            reason: Some(reason),
            ..Self::empty(WatchOutcome::Unavailable)
        }
    }

    /// A wait that reached its explicit `--timeout` with outstanding targets.
    pub fn timeout(remaining: Vec<String>) -> Self {
        Self {
            remaining,
            ..Self::empty(WatchOutcome::Timeout)
        }
    }

    /// Attach the current Inbox cursor so the next wait can resume without a gap.
    pub fn with_inbox_cursor(mut self, inbox_cursor: Option<String>) -> Self {
        self.inbox_cursor = inbox_cursor;
        self
    }

    /// Attach an opaque continuation for a budget-bounded attention scan.
    pub fn with_continuation(mut self, continuation: Option<String>) -> Self {
        self.continuation = continuation;
        self
    }

    pub fn timed_out(&self) -> bool {
        self.outcome == WatchOutcome::Timeout
    }
}

/// Whether an Inbox message is an Owner attention signal: a new unread message or a
/// pending decision request.
pub fn is_inbox_attention(message: &InboxMessage) -> bool {
    is_inbox_attention_state(
        message.read_at_ms,
        message.decision.as_ref(),
        message.answer.is_some(),
        message.withdrawn_at_ms,
    )
}

/// The shared Inbox-attention predicate over one unified message row's stored facts.
///
/// Space Chat messages that enter the Inbox and Inbox-only messages both read the same
/// unread/pending-decision rule through this function.
pub fn is_inbox_attention_state(
    read_at_ms: Option<i64>,
    decision: Option<&InboxDecision>,
    answered: bool,
    withdrawn_at_ms: Option<i64>,
) -> bool {
    read_at_ms.is_none() || (decision.is_some() && !answered && withdrawn_at_ms.is_none())
}

/// Whether explicit mention targets include `@owner` or `@admin`.
///
/// Shared by the Store Chat preflight, which builds the Inbox flag from parsed
/// [`crate::chat::MentionTarget`]s, and by occurrence emission over stored message rows.
pub fn mentions_include_owner_or_admin(mentions: &[String]) -> bool {
    mentions
        .iter()
        .any(|target| matches!(target.as_str(), "owner" | "admin"))
}

/// Whether a Space Chat message explicitly mentions `@owner` or `@admin`.
pub fn mentions_owner_or_admin(message: &SpaceMessage) -> bool {
    mentions_include_owner_or_admin(&message.mentions)
}

/// Snapshot of one Worker's connectivity and approval state used for attention diffs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WatchWorkerBaseline {
    pub online: bool,
    pub revoked: bool,
    pub approval: WorkerApprovalStatus,
}

impl From<&SnapshotWorker> for WatchWorkerBaseline {
    fn from(worker: &SnapshotWorker) -> Self {
        Self {
            online: worker.online,
            revoked: worker.revoked,
            approval: worker.approval,
        }
    }
}

impl WatchWorkerBaseline {
    fn approved(&self) -> bool {
        !self.revoked && self.approval == WorkerApprovalStatus::Approved
    }

    fn pending(&self) -> bool {
        !self.revoked && self.approval == WorkerApprovalStatus::Pending
    }
}

/// Tracks Worker snapshots and reports offline / pending-approval transitions.
#[derive(Default)]
pub struct WatchWorkerTracker {
    armed: bool,
    known: HashMap<WorkerId, WatchWorkerBaseline>,
}

impl WatchWorkerTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// The compact connectivity and approval baseline for every known Worker.
    pub fn baselines(&self) -> HashMap<WorkerId, WatchWorkerBaseline> {
        self.known.clone()
    }

    /// Restore an armed baseline captured by a continuation cursor.
    pub fn restore(
        &mut self,
        baselines: impl IntoIterator<Item = (WorkerId, WatchWorkerBaseline)>,
    ) {
        self.known = baselines.into_iter().collect();
        self.armed = true;
    }

    /// Establish the initial baseline without emitting events.
    pub fn arm(&mut self, workers: &[SnapshotWorker]) {
        self.known = workers
            .iter()
            .map(|worker| (worker.worker_id.clone(), WatchWorkerBaseline::from(worker)))
            .collect();
        self.armed = true;
    }

    /// Establish the first baseline if needed, then report transitions.
    pub fn observe(&mut self, workers: &[SnapshotWorker]) -> Vec<WatchWorkerEvent> {
        if !self.armed {
            self.arm(workers);
            return Vec::new();
        }
        let mut events = Vec::new();
        for worker in workers {
            let current = WatchWorkerBaseline::from(worker);
            let previous = self.known.get(&worker.worker_id);
            if previous.is_some_and(|previous| previous.approved() && previous.online)
                && current.approved()
                && !current.online
            {
                events.push(WatchWorkerEvent::new(
                    worker.worker_id.clone(),
                    WatchWorkerEventKind::Offline,
                ));
            }
            // A revoked Worker re-pairing with the same ID starts a new pending approval
            // decision and must wake like any other pending Worker.
            if current.pending() && !previous.is_some_and(WatchWorkerBaseline::pending) {
                events.push(WatchWorkerEvent::new(
                    worker.worker_id.clone(),
                    WatchWorkerEventKind::PendingApproval,
                ));
            }
            self.known.insert(worker.worker_id.clone(), current);
        }
        // A Worker that disappeared from the authoritative list was online and is now
        // absent. Report that once, then forget it so a later reappearance is a new baseline.
        let seen: HashSet<WorkerId> = workers
            .iter()
            .map(|worker| worker.worker_id.clone())
            .collect();
        let missing: Vec<WorkerId> = self
            .known
            .iter()
            .filter(|(worker_id, previous)| {
                !seen.contains(*worker_id) && previous.approved() && previous.online
            })
            .map(|(worker_id, _)| worker_id.clone())
            .collect();
        for worker_id in missing {
            events.push(WatchWorkerEvent::new(
                worker_id.clone(),
                WatchWorkerEventKind::Offline,
            ));
            self.known.remove(&worker_id);
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{MessageSenderKind, MessageVisibility};
    use crate::inbox::InboxDecision;

    fn inbox(
        read_at_ms: Option<i64>,
        decision: Option<InboxDecision>,
        withdrawn: Option<i64>,
    ) -> InboxMessage {
        InboxMessage {
            id: "msg_00000000000000000000000000000001".to_owned(),
            sender_worker_id: WorkerId::new("0000000000000000").unwrap(),
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            markdown: "note".to_owned(),
            created_at_ms: 100,
            read_at_ms,
            decision,
            answer: None,
            withdrawn_at_ms: withdrawn,
        }
    }

    fn space_message(mentions: &[&str]) -> SpaceMessage {
        SpaceMessage {
            id: "msg_00000000000000000000000000000001".to_owned(),
            space_id: SpaceId::new("myrlet"),
            sender_kind: MessageSenderKind::Task,
            sender_worker_id: Some(WorkerId::new("0000000000000000").unwrap()),
            task_id: Some(TaskId::new("ABCDEFGHJKMNPQRS").unwrap()),
            markdown: "hello".to_owned(),
            created_at_ms: 100,
            decision: None,
            answer: None,
            withdrawn_at_ms: None,
            mentions: mentions.iter().map(|m| (*m).to_owned()).collect(),
            deliveries: Vec::new(),
            in_inbox: false,
            visibility: MessageVisibility::Space,
        }
    }

    #[test]
    fn attention_requires_unread_or_pending_decision() {
        assert!(is_inbox_attention(&inbox(None, None, None)));
        assert!(!is_inbox_attention(&inbox(Some(200), None, None)));
        assert!(is_inbox_attention(&inbox(
            Some(200),
            Some(InboxDecision::default()),
            None
        )));
        assert!(!is_inbox_attention(&inbox(
            Some(200),
            Some(InboxDecision::default()),
            Some(300)
        )));
    }

    #[test]
    fn worker_tracker_reports_offline_and_repending_transitions_once() {
        let worker_id = WorkerId::new("0000000000000000").unwrap();
        let worker = |online: bool, revoked: bool, approval: WorkerApprovalStatus| SnapshotWorker {
            worker_id: worker_id.clone(),
            online,
            revoked,
            approval,
            permission_tier: crate::PermissionTier::Worker,
            draining: false,
            last_seen_at_ms: None,
            active_tasks: 0,
            inventory: None,
            unknown_capabilities: Vec::new(),
            name: None,
            metrics: Default::default(),
        };
        let mut tracker = WatchWorkerTracker::new();
        assert!(tracker
            .observe(&[worker(true, false, WorkerApprovalStatus::Approved)])
            .is_empty());
        let offline = tracker.observe(&[worker(false, false, WorkerApprovalStatus::Approved)]);
        assert_eq!(offline.len(), 1);
        assert_eq!(offline[0].event, WatchWorkerEventKind::Offline);
        let re_pending = tracker.observe(&[worker(false, false, WorkerApprovalStatus::Pending)]);
        assert_eq!(re_pending.len(), 1);
        assert_eq!(re_pending[0].event, WatchWorkerEventKind::PendingApproval);
        assert!(tracker
            .observe(&[worker(false, false, WorkerApprovalStatus::Pending)])
            .is_empty());
        let mut tracker = WatchWorkerTracker::new();
        tracker.arm(&[worker(true, false, WorkerApprovalStatus::Approved)]);
        let gone = tracker.observe(&[]);
        assert_eq!(gone.len(), 1);
        assert_eq!(gone[0].event, WatchWorkerEventKind::Offline);
        assert!(tracker.observe(&[]).is_empty());
        let mut fresh = WatchWorkerTracker::new();
        fresh.arm(&[]);
        let first = fresh.observe(&[worker(false, false, WorkerApprovalStatus::Pending)]);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].event, WatchWorkerEventKind::PendingApproval);
        assert!(fresh
            .observe(&[worker(false, false, WorkerApprovalStatus::Pending)])
            .is_empty());
    }

    #[test]
    fn recognizes_only_owner_or_admin_mentions() {
        assert!(mentions_owner_or_admin(&space_message(&["owner"])));
        assert!(mentions_owner_or_admin(&space_message(&[
            "task:ABCDEFGHJKMNPQRS",
            "admin"
        ])));
        assert!(!mentions_owner_or_admin(&space_message(&[
            "review-a", "dev"
        ])));
        assert!(!mentions_owner_or_admin(&space_message(&[])));
    }
}
