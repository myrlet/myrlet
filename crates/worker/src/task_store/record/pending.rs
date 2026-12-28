//! Durable pending report intents, cancel answer, and Deliverable staging entries.

use std::path::PathBuf;

use protocol::{CancelState, ProgressFileDocument, ProgressReportRequest};
use serde::{Deserialize, Serialize};

use crate::progress_watch::ProgressSnapshot;

/// One Progress write the Worker has decided to send and not yet had acknowledged.
///
/// Progress is Round-scoped: the report names the Round it belongs to. The intent stores the
/// whole normalized report, so a replay after a lost acknowledgement or a Worker restart sends
/// exactly the same body under the same `observedAtMs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingProgress {
    pub round_number: u32,
    pub observed_at_ms: i64,
    /// Lowercase hex SHA-256 of the canonical report encoding.
    pub sha256: String,
    /// Canonical known-field report to send.
    pub report: ProgressFileDocument,
}

impl PendingProgress {
    /// Build the durable intent for one validated snapshot at a fixed stamp.
    pub fn new(round_number: u32, observed_at_ms: i64, snapshot: &ProgressSnapshot) -> Self {
        Self {
            round_number,
            observed_at_ms,
            sha256: snapshot.sha256.clone(),
            report: snapshot.document.clone(),
        }
    }

    /// The HTTP report this intent sends: the exact stored report under its stored stamp.
    pub fn report(&self) -> ProgressReportRequest {
        ProgressReportRequest {
            round_number: self.round_number,
            observed_at_ms: self.observed_at_ms,
            report: self.report.clone(),
        }
    }
}

/// One Result write the Worker has decided to send and not yet had acknowledged.
///
/// The intent stores the exact body (`text`, and the digest of that text) under the exact
/// `observedAtMs` so a replay after a crash, a lost acknowledgement, or a Worker restart
/// sends byte-identical content instead of inventing a newer stamp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingResult {
    pub observed_at_ms: i64,
    /// Lowercase hex SHA-256 of `text`; `None` means the intent clears the Hub copy.
    pub sha256: Option<String>,
    /// The exact body to replay (`None` states that there is no Result).
    pub text: Option<String>,
}

impl PendingResult {
    /// Build the durable intent for one Result body at a fixed stamp.
    pub fn new(observed_at_ms: i64, text: Option<String>) -> Self {
        Self {
            observed_at_ms,
            sha256: text.as_deref().map(protocol::result_sha256),
            text,
        }
    }

    /// Whether this intent already carries the content with `sha256` (`None` = no Result).
    pub fn matches(&self, sha256: Option<&str>) -> bool {
        self.sha256.as_deref() == sha256
    }
}

/// Where the local Finish report is: still owed to the Hub, or acknowledged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FinishState {
    /// Local handling ended; the Finish report is still outstanding.
    Pending,
    /// The Hub accepted the Finish.
    Acked,
}

/// The one cancel answer recorded for a Task, whether it was already sent, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelReport {
    pub state: CancelState,
    pub reason: Option<String>,
    /// The Hub acknowledged this answer (stored, duplicate, or authoritatively declined).
    pub acked: bool,
}

/// One explicitly registered Artifact staged locally until the Hub confirms it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingArtifact {
    pub artifact_id: String,
    /// Original display filename; never a path.
    pub name: String,
    pub media_type: Option<String>,
    pub size_bytes: u64,
    /// Lowercase hex SHA-256 of the staged bytes.
    pub sha256: String,
    /// Immutable source Round captured when the local command was accepted; absent when no
    /// Round was provably open then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_round_number: Option<u32>,
    /// `worker/tasks/<taskId>/artifacts/<artifactId>`.
    pub staged_path: PathBuf,
    /// The Hub verified and published the Artifact; the staged copy may be released.
    pub confirmed: bool,
    /// A removal was requested and still owes a Hub DELETE.
    pub remove_pending: bool,
}

/// One explicitly registered Link, retained until the Hub acknowledges its metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingLink {
    pub link_id: String,
    pub title: Option<String>,
    pub url: String,
    /// Immutable source Round captured when the local command was accepted; absent when no
    /// Round was provably open then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_round_number: Option<u32>,
    /// The Hub stored this Link.
    pub registered: bool,
    /// A removal was requested and still owes a Hub DELETE.
    pub remove_pending: bool,
}
