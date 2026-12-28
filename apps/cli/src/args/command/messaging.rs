//! Inbox answer and Space Chat command models.

/// `answer message:<id> --choice-id <id> | --text <text>`.
pub struct AnswerCommand {
    pub id: String,
    pub request: protocol::AnswerMessageRequest,
    pub idempotency_key: Option<String>,
}

/// Space Chat post/list command.
pub enum ChatCommand {
    Post(ChatPostCommand),
    List(ChatListCommand),
}

pub struct ChatPostCommand {
    pub space_id: protocol::SpaceId,
    pub request: protocol::CreateSpaceMessageRequest,
    pub idempotency_key: Option<String>,
}

pub struct ChatListCommand {
    pub space_id: protocol::SpaceId,
    pub limit: Option<u8>,
    pub before: Option<protocol::SpaceMessageCursor>,
}
