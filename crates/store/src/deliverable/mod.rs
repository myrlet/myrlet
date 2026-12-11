//! Hub-managed Deliverable Artifacts and Links (`deliverables.md`, `storage.md`).
//!
//! Artifact metadata and the acknowledged upload prefix live in SQLite; the bytes live in
//! one temporary receiving file per Artifact and, once verified, one published file under
//! `hub/artifacts/{taskId}/{artifactId}`. SQLite and the filesystem are not one atomic
//! transaction, so the rules are explicit and small:
//!
//! - a chunk is acknowledged only after its bytes are synced to the receiving file;
//! - an Artifact is published by an atomic rename after its exact length and SHA-256 match;
//! - an unconfirmed row is never part of a Task read or a download;
//! - startup reconciliation uses the metadata and the files to recover or discard an
//!   interrupted upload or finalization and removes unreferenced files.
//!
//! Links store metadata only. The Hub never fetches, proxies, or caches a linked resource.
//!
//! The module is split by responsibility: [`storage`] owns paths, private-directory checks,
//! and the stored Artifact row; [`upload`] owns registration, chunks, finalization, reads,
//! and deletion; [`recovery`] owns startup reconciliation and expired-upload pruning; and
//! [`links`] owns Link metadata.

mod links;
mod recovery;
mod storage;
mod upload;

#[cfg(any(test, feature = "test-support"))]
use crate::error::StoreError;

pub use links::{delete_link, register_link};
pub use recovery::{prune_artifacts, reconcile_artifacts};
pub use upload::{
    delete_artifact, finalize_artifact, load_confirmed_artifact_metadata, read_artifact_file,
    record_artifact_chunk, register_artifact,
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
