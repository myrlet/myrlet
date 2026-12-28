//! Delete command model for typed-locator resources.

/// `delete <target>`.
pub enum DeleteCommand {
    Space {
        id: String,
    },
    Prompt {
        id: String,
    },
    Capability {
        name: String,
    },
    Schedule {
        id: String,
        idempotency_key: Option<String>,
    },
    Role {
        name: String,
    },
    Webhook {
        id: String,
    },
    EventSubscription {
        id: String,
    },
}
