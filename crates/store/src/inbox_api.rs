//! Async `HubStore` facade for the shared operator Inbox.
//!
//! Validation and every authorization recheck stay in [`crate::inbox`], so a direct call
//! cannot bypass the rules the HTTP layer relies on.

use protocol::{
    AnswerMessageRequest, CreateMessageRequest, HubEventEnvelope, InboxCursor, InboxMessage,
    InboxPage, InboxSummaryCursor, InboxSummaryPage, SpaceId, TaskControlReply,
    UpdateMessageRequest,
};

use crate::{access::Coordinator, inbox};

pub type InboxMutation = (InboxMessage, Option<HubEventEnvelope>, bool);

store_facade! {
    conn,
    inbox_get(caller: Coordinator, id: String) -> InboxMessage {
        inbox::get_message(conn, &caller, &id)
    }
    inbox_list(caller: Coordinator, limit: usize, cursor: Option<InboxCursor>) -> InboxPage {
        inbox::list_messages(conn, &caller, limit, cursor)
    }
    inbox_summary(
        caller: Coordinator,
        limit: usize,
        cursor: Option<InboxSummaryCursor>,
    ) -> InboxSummaryPage {
        inbox::summary(conn, &caller, limit, cursor)
    }
    inbox_summary_for_space(
        caller: Coordinator,
        limit: usize,
        cursor: Option<InboxSummaryCursor>,
        space_id: SpaceId,
    ) -> InboxSummaryPage {
        inbox::summary_for_space(conn, &caller, limit, cursor, &space_id)
    }
    inbox_create(
        key: String,
        caller: Coordinator,
        request: CreateMessageRequest,
        now_ms: i64,
    ) -> InboxMutation {
        inbox::create_message(conn, &key, &caller, &request, now_ms)
            .map(|outcome| (outcome.message, outcome.event, outcome.replay))
    }
    inbox_create_notified(
        key: String,
        caller: Coordinator,
        request: CreateMessageRequest,
        now_ms: i64,
    ) -> (
        InboxMessage,
        Option<HubEventEnvelope>,
        bool,
        Option<protocol::EventOccurrence>,
    ) {
        inbox::create_message(conn, &key, &caller, &request, now_ms).map(|outcome| {
            (
                outcome.message,
                outcome.event,
                outcome.replay,
                outcome.notification,
            )
        })
    }
    inbox_update(
        key: String,
        caller: Coordinator,
        id: String,
        request: UpdateMessageRequest,
        now_ms: i64,
    ) -> InboxMutation {
        inbox::update_message(conn, &key, &caller, &id, &request, now_ms)
    }
    inbox_answer_preflight(
        key: String,
        caller: Coordinator,
        id: String,
        request: AnswerMessageRequest,
    ) -> inbox::AnswerPreparation {
        inbox::answer_preflight(conn, &key, &caller, &id, &request)
    }
    inbox_answer_record(
        key: String,
        commit: inbox::AnswerCommit,
        id: String,
        request: AnswerMessageRequest,
        append_reply: TaskControlReply,
        now_ms: i64,
    ) -> InboxMutation {
        inbox::answer_record(conn, &key, commit, &id, &request, append_reply, now_ms)
    }
}
