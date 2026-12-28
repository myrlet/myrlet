//! Per-wait resume-scan state and decision assembly for the attention wait.

use tokio::time::Instant;

use protocol::{is_inbox_attention, InboxMessage};

use super::super::attention_chat::ChatWatch;
use super::super::inbox_wait::InboxWatch;
use super::super::resume::{self, ActiveInboxScan, CompletedInboxScan, ResumeDriver};
use super::super::TARGET_POLL_INTERVAL;
use super::wait::deadline_attention_decision;
use crate::output::{
    WatchChatMention, WatchDecision, WatchInboxMessage, WatchTerminal, WatchWorkerEvent,
};

/// Resume-scan state accumulated while walking replayed `inbox.changed` signals.
#[derive(Default)]
pub(crate) struct AttentionResumeState {
    pub(crate) position: Option<(u64, String)>,
    pub(crate) inbox_scan: Option<ActiveInboxScan>,
    pub(crate) completed_scan: Option<CompletedInboxScan>,
    pub(crate) chat_armed: bool,
    pub(crate) confirmed: Vec<InboxMessage>,
    pub(crate) pending_terminals: Vec<WatchTerminal>,
    pub(crate) pending_workers: Vec<WatchWorkerEvent>,
    /// Whether the bounded Chat budget for the latest arm is exhausted (a failed poll, a
    /// completed scan, or elapsed budget). Successful fast page progress keeps it false so
    /// later pages are followed before finalizing a held decision.
    pub(crate) chat_poll_ready: bool,
    pub(crate) chat_budget_until: Option<Instant>,
}

impl AttentionResumeState {
    pub(crate) fn for_event(&mut self, event_seq: u64, epoch_id: &str) {
        let position = (event_seq, epoch_id.to_owned());
        if self.position.as_ref() != Some(&position) {
            self.position = Some(position);
            self.inbox_scan = None;
            self.chat_armed = false;
        }
    }

    pub(crate) fn add_confirmed(&mut self, messages: Vec<InboxMessage>) {
        for message in messages {
            if !self
                .confirmed
                .iter()
                .any(|existing| existing.id == message.id)
            {
                self.confirmed.push(message);
            }
        }
    }

    pub(crate) fn has_pending_match(&self) -> bool {
        !self.pending_terminals.is_empty() || !self.pending_workers.is_empty()
    }

    pub(crate) fn arm_chat(&mut self) {
        self.chat_armed = true;
        self.chat_poll_ready = false;
        self.chat_budget_until = Some(Instant::now() + TARGET_POLL_INTERVAL);
    }

    pub(crate) fn observe_chat_poll(
        &mut self,
        chats: &ChatWatch,
        progressed: bool,
        exhausted: bool,
        now: Instant,
    ) {
        if !chats.has_pending_resume() {
            self.chat_poll_ready = true;
            return;
        }
        if exhausted {
            self.chat_poll_ready = true;
            return;
        }
        if progressed {
            if self
                .chat_budget_until
                .is_some_and(|deadline| now >= deadline)
            {
                self.chat_poll_ready = true;
            }
            return;
        }
        // A Ready result that still reports pending work means a match returned early.
        self.chat_poll_ready = true;
    }

    pub(crate) fn waiting_for_chat_poll(&self, chats: &ChatWatch) -> bool {
        (self.has_pending_match() || !self.confirmed.is_empty())
            && chats.has_pending_resume()
            && !self.chat_poll_ready
    }

    pub(crate) fn partial_messages(&self) -> Vec<InboxMessage> {
        self.inbox_scan
            .as_ref()
            .map(|scan| {
                scan.messages()
                    .iter()
                    .filter(|message| is_inbox_attention(message))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }
}

pub(crate) fn resume_attention_decision(
    state: &AttentionResumeState,
    terminals: Vec<WatchTerminal>,
    chat_mentions: Vec<WatchChatMention>,
    workers: Vec<WatchWorkerEvent>,
    partial: Option<Vec<InboxMessage>>,
) -> WatchDecision {
    let mut messages = state.confirmed.clone();
    let partial_present = partial.is_some();
    if let Some(partial) = partial {
        for message in partial {
            if !messages.iter().any(|existing| existing.id == message.id) {
                messages.push(message);
            }
        }
    }
    let cursor = if partial_present {
        None
    } else {
        resume::newest_inbox_cursor(&messages)
    };
    WatchDecision::matched_attention(
        terminals,
        resume::watch_inbox_messages(messages),
        cursor,
        chat_mentions,
        workers,
    )
}

/// Finalize pending resume signals only after a bounded Chat poll has run for the latest
/// arm. While the scan is still incomplete the held cursor stays before the unfinished
/// work; once complete the hold is released and confirmed mentions remain included by the
/// main polling path.
pub(crate) fn finalize_pending_attention(
    state: &mut AttentionResumeState,
    resume: &mut ResumeDriver,
    chats: &mut ChatWatch,
) -> Option<WatchDecision> {
    if !state.has_pending_match() && state.confirmed.is_empty() {
        return None;
    }
    if chats.has_pending_resume() && !state.chat_poll_ready {
        return None;
    }
    if !chats.has_pending_resume() {
        resume.release_cursor();
    }
    let chat_mentions = chats
        .take_confirmed_mentions()
        .into_iter()
        .map(WatchChatMention::from)
        .collect();
    let terminals = std::mem::take(&mut state.pending_terminals);
    let workers = std::mem::take(&mut state.pending_workers);
    Some(resume_attention_decision(
        state,
        terminals,
        chat_mentions,
        workers,
        None,
    ))
}

/// Preserve any confirmed resume-scan attention messages on a deadline without advancing
/// past the unfinished resume event's safe cursor.
pub(crate) fn deadline_attention_with_pending(
    inbox: &mut InboxWatch,
    chats: &mut ChatWatch,
    resume_state: &AttentionResumeState,
    resume_enabled: bool,
) -> WatchDecision {
    let decision = deadline_attention_decision(inbox, chats);
    let terminals = resume_state.pending_terminals.clone();
    let workers = resume_state.pending_workers.clone();
    let has_pending_match = !terminals.is_empty() || !workers.is_empty();
    let partial = resume_state.partial_messages();
    let mut pending = resume_state.confirmed.clone();
    for message in partial {
        if !pending.iter().any(|existing| existing.id == message.id) {
            pending.push(message);
        }
    }
    if pending.is_empty() && !resume_enabled && !has_pending_match {
        return decision;
    }
    let mut messages = decision.messages;
    for message in pending {
        if !messages.iter().any(|existing| existing.id == message.id) {
            messages.push(WatchInboxMessage::from(message));
        }
    }
    let partial_present = resume_state.inbox_scan.is_some();
    let cursor = if partial_present || (resume_enabled && messages.is_empty()) {
        None
    } else if !resume_state.confirmed.is_empty() {
        resume::newest_inbox_cursor(&resume_state.confirmed)
    } else {
        decision.inbox_cursor
    };
    if messages.is_empty() && decision.chat_mentions.is_empty() && !has_pending_match {
        return WatchDecision::timeout(Vec::new()).with_inbox_cursor(cursor);
    }
    WatchDecision::matched_attention(terminals, messages, cursor, decision.chat_mentions, workers)
}
