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
    #[error("an older report observation stamp was rejected")]
    StaleWrite,
    #[error("the lifecycle report sequence skips a value")]
    LifecycleGap,
    #[error("the lifecycle report conflicts with stored evidence")]
    LifecycleConflict,
    #[error("the worker lacks owner-tier coordination authority")]
    OwnerTierRequired,
    #[error("the worker is not the effective owner of this task or an ancestor")]
    NotTaskOwner,
    #[error("the worker does not have execute access to this task's Space")]
    SpaceAccessDenied,
    #[error("only the direct effective Owner may schedule a draft. An ownerless draft requires Owner takeover first")]
    ScheduleOwnerRequired,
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
    #[error("the context snapshot is {size} bytes, exceeding the {limit} byte limit")]
    ContextSnapshotTooLarge { size: usize, limit: usize },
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
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("internal store failure: {0}")]
    Internal(String),
    #[error("unauthorized")]
    Unauthorized,
    #[error("the operation is not available to this principal")]
    Forbidden,
    #[error("device authorization was denied")]
    DeviceDenied,
    #[error("device authorization expired")]
    DeviceExpired,
    #[error("device authorization was already redeemed")]
    DeviceConsumed,
    #[error("device authorization creation rate exceeded")]
    RateLimited,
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
