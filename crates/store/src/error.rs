//! Typed storage errors; the Hub maps them to stable HTTP codes and fixed messages.

use thiserror::Error;

/// Failure from one Hub SQLite operation. Inner SQLite/JSON causes never reach clients.
#[derive(Debug, Error)]
pub enum StoreError {
    #[error("record not found")]
    NotFound,
    #[error("idempotency key was reused with a different request")]
    IdempotencyConflict,
    #[error("illegal state transition")]
    InvalidTransition,
    #[error("the task already has a committed claim")]
    AlreadyClaimed,
    #[error("the worker Slot already holds an active claim")]
    SlotOccupied,
    #[error("an older report observation stamp was rejected")]
    StaleWrite,
    #[error("the lifecycle report sequence skips a value")]
    LifecycleGap,
    #[error("the lifecycle report conflicts with stored evidence")]
    LifecycleConflict,
    #[error("the worker lacks owner-tier Task management authority")]
    OwnerTierRequired,
    #[error("the worker does not have collaborate access to this task's Space")]
    NotTaskOwner,
    #[error("the worker does not have collaborate access to this task's Space")]
    SpaceAccessDenied,
    #[error("a capability with this name already exists")]
    CapabilityExists,
    #[error("a live task still requires this capability")]
    CapabilityInUse,
    #[error("a space with this id already exists")]
    SpaceExists,
    #[error("a task still references this space")]
    SpaceInUse,
    #[error("the general space cannot be deleted")]
    SpaceProtected,
    #[error("a webhook with this id already exists")]
    WebhookExists,
    #[error("the Hub already has the maximum number of dynamic webhooks")]
    WebhookLimitExceeded,
    #[error("active MCP Event subscriptions reached the limit of {max}")]
    EventSubscriptionLimitExceeded { max: usize },
    #[error("the context snapshot is {size} bytes, exceeding the {limit} byte limit")]
    ContextSnapshotTooLarge { size: usize, limit: usize },
    #[error("document revision conflict; current revision is {current_revision}")]
    DocumentConflict { current_revision: u64 },
    #[error("archive conflicts with confirmed content")]
    ArchiveConflict,
    #[error("archive exceeds the fixed size bound")]
    ArchiveTooLarge,
    #[error("archive verification failed: the declared length or checksum does not match")]
    ArchiveVerificationFailed,
    #[error("the Artifact ID was reused with different metadata or bytes")]
    ArtifactConflict,
    #[error("Artifact verification failed: the length or checksum does not match")]
    ArtifactVerificationFailed,
    #[error("the Task already has the maximum number of Artifacts")]
    ArtifactLimitExceeded,
    #[error("the Artifact exceeds a fixed size bound")]
    ArtifactTooLarge,
    #[error("the Link ID was reused with different metadata")]
    LinkConflict,
    #[error("the Task already has the maximum number of Links")]
    LinkLimitExceeded,
    #[error("the Inbox decision request already has an answer")]
    InboxAlreadyAnswered,
    #[error("the Inbox decision request was withdrawn")]
    InboxWithdrawn,
    #[error("the source Round does not belong to this Task")]
    SourceRoundNotFound,
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("internal store failure: {0}")]
    Internal(String),
    #[error("unauthorized")]
    Unauthorized,
    #[error("the operation is not available to this principal")]
    Forbidden,
    #[error("a remote admin cannot revoke its own credential")]
    CannotRevokeOwnCredential,
    #[error("no Web login credential is provisioned")]
    WebAdminTokenNotProvisioned,
    #[error("a Web login credential is already provisioned")]
    WebAdminCredentialExists,
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Path(#[from] protocol::PathError),
}

impl StoreError {
    /// Compact constructor for a caller-caused validation failure.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::InvalidInput(message.into())
    }

    /// A failure of the store's own machinery (closed writer, poisoned lock, unsafe path).
    ///
    /// The Hub maps this to an opaque `500` and logs the cause, so an operator can diagnose
    /// it without the cause ever reaching a client.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::Internal(message.into())
    }

    /// A stored value that no longer decodes. Reuses the SQLite failure class so the Hub
    /// reports a logged internal error and never blames the client for a corrupt database.
    pub(crate) fn corrupt(message: impl Into<String>) -> Self {
        Self::Sqlite(rusqlite::Error::InvalidParameterName(message.into()))
    }
}

/// Decode one stored canonical identifier, treating a noncanonical row value as a corrupt
/// SQLite conversion rather than a client input error.
pub(crate) fn stored_id<T>(column: &str, raw: String) -> rusqlite::Result<T>
where
    T: TryFrom<String, Error = protocol::InvalidId>,
{
    T::try_from(raw).map_err(|_| {
        rusqlite::Error::InvalidParameterName(format!(
            "stored {column} is not a canonical identifier"
        ))
    })
}
