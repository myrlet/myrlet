//! Hub-managed Deliverable Artifacts and Links (`deliverables.md`, `storage.md`).
//!
//! A verified file moves into place between durable intent and confirmation.
//! Links store metadata only. The Hub never fetches a linked resource.

mod links;
mod recovery;
mod storage;
mod upload;

use std::fs::File;

use rusqlite::{params, Connection, OptionalExtension};

use protocol::TaskId;

use crate::error::StoreError;

pub use links::{delete_link, register_link};
pub use recovery::{prune_artifacts, reconcile_artifacts};
#[cfg(any(test, feature = "test-support"))]
pub use upload::test_hooks;
pub(crate) use upload::{
    confirm as confirm_artifact, install as install_artifact, prepare as prepare_artifact,
};
pub use upload::{
    delete_artifact, load_confirmed_artifact_metadata, read_artifact_file, VerifiedArtifact,
};

/// A supplied source Round must be positive and exist on the same Task, open or settled.
///
/// Absence is valid and means the origin is unknown. This validates metadata only; it never
/// creates a Round and never depends on Begin arrival order.
pub(crate) fn validate_source_round(
    conn: &Connection,
    task_id: &TaskId,
    source_round_number: Option<u32>,
) -> Result<(), StoreError> {
    let Some(number) = source_round_number else {
        return Ok(());
    };
    if number == 0 {
        return Err(StoreError::invalid("the source Round must be positive"));
    }
    let exists = conn
        .query_row(
            "SELECT 1 FROM task_rounds WHERE task_id = ?1 AND number = ?2",
            params![task_id.as_str(), i64::from(number)],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .is_some();
    if !exists {
        return Err(StoreError::SourceRoundNotFound);
    }
    Ok(())
}

/// One verified, confirmed Artifact ready to download.
pub struct ArtifactDownload {
    pub name: String,
    pub media_type: Option<String>,
    pub size_bytes: u64,
    pub sha256: String,
    pub file: File,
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
