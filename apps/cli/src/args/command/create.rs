//! Create command model for resource and local-admin targets.

use protocol::ApiCredentialTier;

/// `create <target>`.
pub enum CreateCommand {
    Message {
        request: protocol::CreateMessageRequest,
        idempotency_key: Option<String>,
    },
    /// A draft needs only a title.
    Task {
        idempotency_key: Option<String>,
        title: String,
        prompt: Option<String>,
        space_id: Option<protocol::SpaceId>,
        priority: protocol::TaskPriority,
    },
    /// One Role blueprint read from --file or built from role flags.
    Role {
        name: String,
        request: Box<protocol::PutRoleRequest>,
    },
    /// One standalone Schedule with a Task Definition template.
    Schedule {
        idempotency_key: Option<String>,
        request: Box<protocol::CreateScheduleRequest>,
    },
    /// One dynamic SQLite outbound webhook; secrets are read from standard input.
    Webhook {
        request: Box<protocol::CreateWebhookRequest>,
        secret_stdin: bool,
        bearer_token_stdin: bool,
        header_stdin: Option<String>,
        test: bool,
    },
    /// A new per-device CLI/API credential; printed once.
    Credential {
        tier: ApiCredentialTier,
        label: Option<String>,
        local: bool,
    },
    Space {
        id: String,
        name: String,
    },
    Capability {
        name: String,
        description: String,
    },
    /// The initial Web Admin Token; always a Hub-local Root operation.
    WebToken,
    /// The initial operator-chosen Web login passphrase; always Hub-local Root, read from
    /// the controlling terminal by the executor in [`Command::web_password`].
    Password,
}
