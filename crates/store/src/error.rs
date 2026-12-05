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
    #[error("the worker lacks owner-tier coordination authority")]
    OwnerTierRequired,
    #[error("the worker is not the effective owner of this task or an ancestor")]
    NotTaskOwner,
    #[error("a capability with this name already exists")]
    CapabilityExists,
    #[error("a live task still requires this capability")]
    CapabilityInUse,
    #[error("a workspace with this id already exists")]
    WorkspaceExists,
    #[error("a task still references this workspace")]
    WorkspaceInUse,
    #[error("the general workspace cannot be deleted")]
    WorkspaceProtected,
    #[error("the context snapshot is {size} bytes, exceeding the {limit} byte limit")]
    ContextSnapshotTooLarge { size: usize, limit: usize },
    #[error("archive chunk offset does not continue the accepted prefix")]
    ArchiveOffsetGap,
    #[error("archive chunk conflicts with already accepted bytes")]
    ArchiveConflict,
    #[error("archive exceeds the fixed size bound")]
    ArchiveTooLarge,
    #[error("archive verification failed: the declared length or checksum does not match")]
    ArchiveVerificationFailed,
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("event cursor is older than the retained window")]
    CursorExpired,
    #[error("unauthorized")]
    Unauthorized,
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Path(#[from] myrlet_protocol::PathError),
}

impl StoreError {
    /// Compact constructor for the store's own validation rules.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::InvalidInput(message.into())
    }

    /// A stored value that no longer decodes. Reuses the SQLite failure class so the Hub
    /// reports a logged internal error and never blames the client for a corrupt database.
    pub(crate) fn corrupt(message: impl Into<String>) -> Self {
        Self::Sqlite(rusqlite::Error::InvalidParameterName(message.into()))
    }
}
