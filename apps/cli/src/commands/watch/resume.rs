//! Resumable Hub event-stream pump for `watch --after-event`.
//!
//! The pump keeps the transport read position (`eventSeq`/`epochId`) for reconnects, while
//! the wait loop advances a separate decision cursor only after each event has been fully
//! classified and its authoritative check has completed. Events whose checks are still
//! unresolved stay at the front and are retried instead of being skipped.

mod checks;
mod driver;
mod events;
mod inbox;
mod replay_output;
mod stream;

#[cfg(test)]
mod tests;

pub(super) use checks::{failed_task, read_task, settled_task, worker_events, Check};
pub(super) use driver::{pause_or_event, ResumeDriver};
pub(super) use events::{
    failed_event_task_id, is_settlement, notification_field, worker_offline_id, worker_pending_id,
    ResumeInterest,
};
pub(super) use inbox::{
    newest_inbox_cursor, push_unique_round, watch_inbox_messages, ActiveInboxScan,
    CompletedInboxScan, InboxScanStep,
};
