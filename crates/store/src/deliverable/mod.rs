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

pub use links::{delete_link, register_link};
pub use recovery::{prune_artifacts, reconcile_artifacts};
pub use upload::{
    delete_artifact, finalize_artifact, read_artifact, record_artifact_chunk, register_artifact,
};

/// One verified, confirmed Artifact ready to download.
pub struct ArtifactDownload {
    pub name: String,
    pub media_type: Option<String>,
    pub size_bytes: u64,
    pub sha256: String,
    pub bytes: Vec<u8>,
}

pub(crate) const EVENT_DELIVERABLE: &str = "task.deliverable";
