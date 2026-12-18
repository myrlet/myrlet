//! Async `HubStore` facade for Space Chat over the unified `messages` table.

use protocol::{
    CreateSpaceMessageRequest, MessageDelivery, SpaceId, SpaceMessage, SpaceMessageCursor,
    SpaceMessagePage,
};

use crate::{access::Coordinator, chat};

store_facade! {
    conn,
    space_message_preflight(
        key: String,
        caller: Coordinator,
        space_id: SpaceId,
        request: CreateSpaceMessageRequest,
    ) -> chat::SpaceMessagePreparation {
        chat::preflight(conn, &key, &caller, &space_id, &request)
    }
    space_message_record(
        key: String,
        caller: Coordinator,
        message_id: String,
        plan: chat::SpaceMessagePreflight,
        deliveries: Vec<MessageDelivery>,
        now_ms: i64,
    ) -> (SpaceMessage, Option<protocol::HubEventEnvelope>, bool) {
        chat::record(conn, &key, &caller, message_id, plan, deliveries, now_ms)
    }
    space_message_list(
        caller: Coordinator,
        space_id: SpaceId,
        limit: usize,
        before: Option<SpaceMessageCursor>,
    ) -> SpaceMessagePage {
        chat::list_space_messages(conn, &caller, &space_id, limit, before)
    }
}
