//! Paged Inbox and Space Chat reads for a bounded attention scan.
//!
//! Each page read advances a single source cursor and records the matches it
//! retains. A source reports `Finished` only once it reaches its immutable
//! baseline or the end of the log, so callers know when advancing a baseline is
//! safe without losing or replaying a message.

use protocol::{
    is_inbox_attention, mentions_owner_or_admin, InboxCursor, SpaceId, SpaceMessageCursor,
    WatchChatMention, WatchDecision, WatchInboxMessage, WatchTerminal, WatchWorkerEvent,
    MAX_INBOX_LIMIT, MAX_SPACE_MESSAGE_LIMIT,
};

use super::super::super::{scoped_coordinator, store};
use super::budget::{serialized_match_bytes, ScanBudget, ScanUsage};
use crate::state::HubState;

/// A deterministic `(created_at_ms, message id)` position in a message log.
pub(super) type Position = (i64, String);

pub(super) enum SourceStep {
    Continue,
    Finished,
    Exhausted,
}

#[derive(Default)]
pub(super) struct Scan {
    pub(super) inbox_resume: Option<Position>,
    pub(super) inbox_newest: Option<Position>,
    pub(super) inbox_finished: bool,
    pub(super) spaces: Vec<SpaceId>,
    pub(super) index: usize,
    pub(super) before: Option<Position>,
    pub(super) chat_newest: Option<Position>,
    pub(super) messages: Vec<WatchInboxMessage>,
    pub(super) mentions: Vec<WatchChatMention>,
    pub(super) terminals: Vec<WatchTerminal>,
    pub(super) workers: Vec<WatchWorkerEvent>,
    pub(super) usage: ScanUsage,
}

impl Scan {
    pub(super) fn push_terminal(&mut self, terminal: WatchTerminal) -> Result<(), String> {
        let bytes = serialized_match_bytes(&terminal)?;
        self.usage.record_match(bytes);
        self.terminals.push(terminal);
        Ok(())
    }

    pub(super) fn push_worker(&mut self, worker: WatchWorkerEvent) -> Result<(), String> {
        let bytes = serialized_match_bytes(&worker)?;
        self.usage.record_match(bytes);
        self.workers.push(worker);
        Ok(())
    }

    pub(super) fn take_decision(&mut self, cursor: Option<String>) -> Option<WatchDecision> {
        if self.messages.is_empty()
            && self.mentions.is_empty()
            && self.terminals.is_empty()
            && self.workers.is_empty()
        {
            return None;
        }
        let cursor = cursor.filter(|_| !self.messages.is_empty());
        Some(WatchDecision::matched_attention(
            std::mem::take(&mut self.terminals),
            std::mem::take(&mut self.messages),
            cursor,
            std::mem::take(&mut self.mentions),
            std::mem::take(&mut self.workers),
        ))
    }

    pub(super) async fn read_inbox_page(
        &mut self,
        state: &HubState,
        baseline: Option<&Position>,
        budget: &ScanBudget,
    ) -> Result<SourceStep, String> {
        if self.usage.budget_reached(budget) {
            return Ok(SourceStep::Exhausted);
        }
        let requested = self.inbox_resume.clone();
        let decoded = requested.as_ref().map(|(created_at_ms, id)| InboxCursor {
            created_at_ms: *created_at_ms,
            id: id.clone(),
        });
        let page = store(
            state
                .store
                .inbox_list(scoped_coordinator()?, MAX_INBOX_LIMIT, decoded)
                .await,
        )?;
        self.usage.record_page();
        if self.inbox_newest.is_none() {
            self.inbox_newest = page
                .messages
                .first()
                .map(|message| (message.created_at_ms, message.id.clone()));
        }
        let mut last_processed: Option<Position> = None;
        for message in page.messages {
            if at_or_before(message.created_at_ms, &message.id, baseline) {
                self.inbox_finished = true;
                self.inbox_resume = None;
                return Ok(SourceStep::Finished);
            }
            let position = (message.created_at_ms, message.id.clone());
            if is_inbox_attention(&message) {
                let item = WatchInboxMessage::from(message);
                let bytes = serialized_match_bytes(&item)?;
                if !self.usage.match_fits(bytes, budget) {
                    if let Some(last_processed) = last_processed {
                        self.inbox_resume = Some(last_processed);
                    } else if requested.is_none() {
                        self.inbox_newest = None;
                    }
                    return Ok(SourceStep::Exhausted);
                }
                self.usage.record_match(bytes);
                self.messages.push(item);
            }
            last_processed = Some(position);
        }
        let next_position = page
            .next_cursor
            .as_deref()
            .map(decode_inbox_position)
            .transpose()?;
        if next_position.is_none() || next_position == requested {
            self.inbox_finished = true;
            self.inbox_resume = None;
            return Ok(SourceStep::Finished);
        }
        self.inbox_resume = next_position;
        Ok(SourceStep::Continue)
    }

    pub(super) async fn read_chat_page(
        &mut self,
        state: &HubState,
        space: SpaceId,
        baseline: Option<&Position>,
        budget: &ScanBudget,
    ) -> Result<SourceStep, String> {
        if self.usage.budget_reached(budget) {
            return Ok(SourceStep::Exhausted);
        }
        let requested = self.before.clone();
        let before = requested
            .as_ref()
            .map(|(created_at_ms, id)| SpaceMessageCursor {
                created_at_ms: *created_at_ms,
                id: id.clone(),
            });
        let page = store(
            state
                .store
                .space_message_list(
                    scoped_coordinator()?,
                    space,
                    MAX_SPACE_MESSAGE_LIMIT,
                    before,
                )
                .await,
        )?;
        self.usage.record_page();
        if requested.is_none() && self.chat_newest.is_none() {
            self.chat_newest = page
                .messages
                .first()
                .map(|message| (message.created_at_ms, message.id.clone()));
        }
        let mut last_processed: Option<Position> = None;
        for message in page.messages {
            if at_or_before(message.created_at_ms, &message.id, baseline) {
                self.before = None;
                return Ok(SourceStep::Finished);
            }
            let position = (message.created_at_ms, message.id.clone());
            if mentions_owner_or_admin(&message) {
                let item = WatchChatMention::from(message);
                let bytes = serialized_match_bytes(&item)?;
                if !self.usage.match_fits(bytes, budget) {
                    if let Some(last_processed) = last_processed {
                        self.before = Some(last_processed);
                    } else if requested.is_none() {
                        self.chat_newest = None;
                    }
                    return Ok(SourceStep::Exhausted);
                }
                self.usage.record_match(bytes);
                self.mentions.push(item);
            }
            last_processed = Some(position);
        }
        let next_position = page
            .next_cursor
            .as_deref()
            .map(decode_space_position)
            .transpose()?;
        if next_position.is_none() || next_position == requested {
            self.before = None;
            return Ok(SourceStep::Finished);
        }
        self.before = next_position;
        Ok(SourceStep::Continue)
    }
}

fn decode_inbox_position(raw: &str) -> Result<Position, String> {
    InboxCursor::decode(raw)
        .map(|cursor| (cursor.created_at_ms, cursor.id))
        .ok_or_else(|| "the Hub returned a malformed Inbox cursor".to_owned())
}

fn decode_space_position(raw: &str) -> Result<Position, String> {
    SpaceMessageCursor::decode(raw)
        .map(|cursor| (cursor.created_at_ms, cursor.id))
        .ok_or_else(|| "the Hub returned a malformed Space Chat cursor".to_owned())
}

fn at_or_before(created: i64, id: &str, baseline: Option<&Position>) -> bool {
    baseline.is_some_and(|(time, key)| (created, id) <= (*time, key.as_str()))
}

pub(super) fn encode_inbox_position((created_at_ms, id): &Position) -> String {
    InboxCursor {
        created_at_ms: *created_at_ms,
        id: id.clone(),
    }
    .encode()
}
