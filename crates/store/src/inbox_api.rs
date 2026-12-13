//! Async `HubStore` facade for the shared operator Inbox.
//!
//! Validation and every authorization recheck stay in [`crate::inbox`], so a direct call
//! cannot bypass the rules the HTTP layer relies on.

use protocol::{
    CreateMessageRequest, HubEventEnvelope, InboxCursor, InboxMessage, InboxPage,
    UpdateMessageRequest,
};

use crate::inbox::{self, InboxCaller};

pub type InboxMutation = (InboxMessage, Option<HubEventEnvelope>, bool);

store_facade! {
    conn,
    inbox_get(caller: InboxCaller, id: String) -> InboxMessage {
        inbox::get_message(conn, &caller, &id)
    }
    inbox_list(caller: InboxCaller, limit: usize, cursor: Option<InboxCursor>) -> InboxPage {
        inbox::list_messages(conn, &caller, limit, cursor)
    }
    inbox_create(
        key: String,
        caller: InboxCaller,
        request: CreateMessageRequest,
        now_ms: i64,
    ) -> InboxMutation {
        inbox::create_message(conn, &key, &caller, &request, now_ms)
    }
    inbox_update(
        key: String,
        caller: InboxCaller,
        id: String,
        request: UpdateMessageRequest,
        now_ms: i64,
    ) -> InboxMutation {
        inbox::update_message(conn, &key, &caller, &id, &request, now_ms)
    }
}
