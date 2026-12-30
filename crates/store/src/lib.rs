//! Hub SQLite persistence: one blocking writer, typed store calls.

use std::path::{Path, PathBuf};

use rusqlite::Connection;

use protocol::{ensure_private_dir, verify_sqlite_sidecars, PathError, TaskReceipt};

/// Generate the pure-forwarding half of the [`HubStore`] async facade.
///
/// Each entry is one `self.db.call(move |conn| ...)` wrapper. The single-writer bridge stays
/// explicit; the macro only removes the repeated signature and closure boilerplate across
/// the facade's many one-line methods. A method that pre- or post-processes its result stays
/// written out by hand.
///
/// `$conn` is a call-site identifier, so the `conn` an entry's body names resolves to the
/// closure parameter the macro binds.
macro_rules! store_facade {
    (
        $conn:ident,
        $(
            $(#[$meta:meta])*
            $name:ident ( $($arg:ident : $ty:ty),* $(,)? ) -> $ret:ty $body:block
        )*
    ) => {
        impl $crate::HubStore {
            $(
                $(#[$meta])*
                pub async fn $name(&self, $($arg: $ty),*) -> Result<$ret, $crate::StoreError> {
                    self.db.call(move |$conn| $body).await
                }
            )*
        }
    };
}

pub mod access;
pub mod activity;
pub mod admin;
pub mod admin_api;
pub mod api_schedules;
pub mod api_tasks;
pub mod api_workers;
pub mod archive;
pub mod backup;
pub mod blocking;
pub mod bundle;
pub mod capability;
pub mod chat;
pub mod chat_api;
pub mod claim;
pub mod commands;
pub mod context;
pub mod context_api;
pub mod deliverable;
pub mod documents;
pub mod documents_api;
pub mod eligibility;
pub mod enrollment;
pub mod error;
pub mod events;
pub mod fleet;
pub mod grants;
pub mod idempotency;
pub mod inbox;
pub mod inbox_api;
pub mod inventory;
pub mod lifecycle;
pub mod mcp_events;
mod mcp_events_api;
mod mcp_events_crypto;
pub mod messages;
pub mod metrics;
pub mod progress;
pub mod prune;
#[cfg(any(test, feature = "test-support"))]
mod query_plan;
pub mod reads;
pub mod reports;
pub mod restore;
pub mod result;
pub mod role_api;
pub mod roles;
pub mod rounds;
pub mod schedules;
mod schema;
pub mod scoped;
pub mod settings;
pub mod space;
pub mod space_api;
pub mod stats;
pub mod task_row;
pub mod tasks;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
pub mod usage_stats;
pub mod webhooks;
mod webhooks_api;
pub mod workers;

pub use admin::AuthenticatedAdmin;
pub use api_tasks::RetentionSweep;
pub use archive::{ArchiveDownload, ArchiveFile};
pub use deliverable::ArtifactDownload;
pub use enrollment::AuthenticatedWorker;
pub use error::StoreError;
pub use mcp_events::{NewSubscription, StoredSubscription};
pub use webhooks::{
    HeadersUpdate, NewWebhook, SecretUpdate, StoredWebhook, StoredWebhookCandidate,
    StoredWebhookWithSecrets, WebhookFilterUpdate, WebhookUpdate,
};

use blocking::BlockingSqlite;

/// Original receipt, notifications to publish after commit, and replay flag.
pub type TaskMutation = (TaskReceipt, Vec<protocol::HubEventEnvelope>, bool);

/// Bundle response, its per-Task events, and the idempotent-replay flag.
pub type BundleOutcome = (
    protocol::TaskBundleImportResponse,
    Vec<protocol::HubEventEnvelope>,
    bool,
);

/// Cancelled Task, the Worker that must receive `task.cancel`, the event, and the replay flag.
pub type CancellationOutcome = (
    TaskReceipt,
    Option<protocol::WorkerId>,
    Option<protocol::HubEventEnvelope>,
    bool,
);

/// Manual-trigger response, the events the transaction wrote, and whether
/// this was an idempotent replay.
pub type TriggerOutcome = (
    protocol::TriggerTaskResponse,
    Vec<protocol::HubEventEnvelope>,
    bool,
);

/// Single-writer Hub SQLite store behind a one-permit async facade.
pub struct HubStore {
    db: BlockingSqlite,
    archives_root: PathBuf,
    /// The Hub data directory (`MYRLET_HOME/hub`) for a file-backed store; `None` in memory.
    hub_dir: Option<PathBuf>,
    /// Serializes destructive Archive pruning and Artifact deletion against online backup capture.
    ///
    /// Backups hold a read permit across the SQLite snapshot and file capture; prune and
    /// retention sweeps and Artifact deletion hold the write permit, so they cannot delete
    /// a file after a backup has snapshotted the row that references it. Ordinary Task reads
    /// and writes never acquire this gate.
    backup_gate: tokio::sync::RwLock<()>,
    /// Gates Artifact publication against reconciliation and deletion.
    ///
    /// Publications hold a read permit across preparation, file installation, and
    /// confirmation. Reconciliation and deletion hold the write permit, so an unconfirmed
    /// file can never be classified as an orphan while its publisher is still active.
    artifact_publication_gate: tokio::sync::RwLock<()>,
    /// Keeps the private temp root alive for in-memory test stores.
    _archives_temp: Option<tempfile::TempDir>,
    /// Local AES-GCM keyring encrypting MCP Events signing secrets at rest.
    mcp_event_keyring: mcp_events_crypto::EventSecretKeyring,
}

impl HubStore {
    /// Open (or create) the Hub database, enforcing private dirs, sidecars, and `0600`.
    pub fn open(db_path: &Path) -> Result<Self, StoreError> {
        let parent = db_path
            .parent()
            .ok_or_else(|| StoreError::internal("database path has no parent directory"))?;
        ensure_private_dir(parent)?;
        verify_sqlite_sidecars(db_path)?;
        let existed = std::fs::symlink_metadata(db_path).is_ok();
        let connection = Connection::open(db_path)?;
        if !existed {
            restrict_database_mode(db_path)?;
        }
        schema::initialize(&connection, !existed)?;
        let archives_root = parent.join("archives");
        archive::cleanup_startup(&connection, &archives_root)?;
        let mcp_event_keyring = mcp_events_crypto::EventSecretKeyring::load_or_create(parent)?;
        Ok(Self {
            db: BlockingSqlite::new(connection),
            archives_root,
            hub_dir: Some(parent.to_path_buf()),
            backup_gate: tokio::sync::RwLock::new(()),
            artifact_publication_gate: tokio::sync::RwLock::new(()),
            _archives_temp: None,
            mcp_event_keyring,
        })
    }

    /// In-memory database with the identical schema, for fast tests.
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let connection = Connection::open_in_memory()?;
        schema::initialize(&connection, false)?;
        let temp = tempfile::tempdir()
            .map_err(|error| StoreError::internal(format!("archive temp root failed: {error}")))?;
        let archives_root = temp.path().join("archives");
        Ok(Self {
            db: BlockingSqlite::new(connection),
            archives_root,
            hub_dir: None,
            backup_gate: tokio::sync::RwLock::new(()),
            artifact_publication_gate: tokio::sync::RwLock::new(()),
            _archives_temp: Some(temp),
            mcp_event_keyring: mcp_events_crypto::EventSecretKeyring::ephemeral(),
        })
    }

    /// Canonical private directory holding compressed Task archives for this store.
    pub fn archives_root(&self) -> &Path {
        &self.archives_root
    }

    /// The Hub data directory for a file-backed store; absent for an in-memory store.
    pub fn hub_dir(&self) -> Option<&Path> {
        self.hub_dir.as_deref()
    }
}

fn restrict_database_mode(db_path: &Path) -> Result<(), StoreError> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(db_path, std::fs::Permissions::from_mode(0o600)).map_err(
        |source| PathError::Io {
            path: db_path.to_path_buf(),
            source,
        },
    )?;
    Ok(())
}
