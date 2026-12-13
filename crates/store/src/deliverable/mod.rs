//! Hub-managed Deliverable Artifacts and Links (`deliverables.md`, `storage.md`).
//!
//! A verified file moves into place between durable intent and confirmation.
//! Links store metadata only. The Hub never fetches a linked resource.

mod links;
mod recovery;
mod storage;
mod upload;

#[cfg(any(test, feature = "test-support"))]
use crate::error::StoreError;

pub use links::{delete_link, register_link};
pub use recovery::{prune_artifacts, reconcile_artifacts};
pub(crate) use upload::publish;
pub use upload::{
    delete_artifact, load_confirmed_artifact_metadata, read_artifact_file, VerifiedArtifact,
};

/// One verified, confirmed Artifact ready to download.
pub struct ArtifactDownload {
    pub name: String,
    pub media_type: Option<String>,
    pub size_bytes: u64,
    pub sha256: String,
    pub bytes: Vec<u8>,
}

/// A confirmed Artifact's stored metadata; the file bytes are read separately.
pub struct ArtifactMetadata {
    pub name: String,
    pub media_type: Option<String>,
    pub size_bytes: u64,
    pub sha256: String,
}

/// The one Deliverable-change event kind, emitted by every Deliverable part (Summary,
/// Result, Artifacts, and Links). This module owns the Deliverable, so it owns the constant.
pub const EVENT_DELIVERABLE: &str = "task.deliverable";

/// `EXPLAIN QUERY PLAN` for the abandoned-Artifact prune.
///
/// Test-only performance guard: `recovery::prune_artifacts` owns the statement; both the
/// sweep and this helper use the same constant, so a predicate change cannot leave the
/// guard planning a stale copy.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_prune_artifacts(conn: &rusqlite::Connection) -> Result<Vec<String>, StoreError> {
    crate::query_plan::explain(
        conn,
        &format!("EXPLAIN QUERY PLAN {}", recovery::PRUNE_ARTIFACTS_SQL),
    )
}
