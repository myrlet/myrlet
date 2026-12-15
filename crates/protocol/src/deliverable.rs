//! The one Task-owned Deliverable: the Task Result, Hub-stored Artifacts, and external
//! Links (`deliverables.md`, `hub-api.md`).
//!
//! A Deliverable has no independent identity: the Task ID is its identity. Result is the
//! one actively maintained Markdown value, appendable or replaceable across Rounds; there
//! is no separate Summary part, because each Round owns its own final output. Artifacts and
//! Links are collections populated only by explicit Worker-mediated writes. Nothing here
//! models a status, verdict, revision, or whole-Deliverable replacement.

use std::path::Path;

use serde::{Deserialize, Serialize};
use url::Url;

use crate::id::TaskId;

/// Maximum Artifact entries (confirmed or receiving) in one Deliverable.
pub const MAX_ARTIFACTS_PER_TASK: usize = 32;
/// Maximum Links in one Deliverable.
pub const MAX_LINKS_PER_TASK: usize = 32;
/// Maximum declared and verified size of one Artifact.
pub const MAX_ARTIFACT_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum aggregate declared and verified Artifact bytes per Task.
pub const MAX_ARTIFACT_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
/// Maximum stored display filename; never used as a filesystem path.
pub const MAX_ARTIFACT_NAME_BYTES: usize = 255;
/// Maximum optional Link display title.
pub const MAX_LINK_TITLE_CHARS: usize = 256;
/// Maximum absolute HTTP(S) Link URL.
pub const MAX_LINK_URL_BYTES: usize = 2048;
/// Abandoned, unconfirmed Artifact uploads are swept after this age. Confirmed Artifacts
/// never expire.
pub const ARTIFACT_UPLOAD_RETENTION_MS: i64 = 24 * 60 * 60 * 1_000;

/// The Task-level Deliverable projection embedded in a full Task read.
///
/// Result is the one nullable Task-wide value. Artifact and Link collections contain only
/// confirmed entries; an unconfirmed upload is never exposed. Per-Round final output is
/// read from the Round, never duplicated here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Deliverable {
    /// Latest Harness-written Markdown Task Result.
    pub result: Option<DeliverableResult>,
    #[serde(default)]
    pub artifacts: Vec<ArtifactMetadata>,
    #[serde(default)]
    pub links: Vec<LinkMetadata>,
}

/// The Deliverable's Result part: the exact Markdown body and its digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliverableResult {
    pub markdown: String,
    /// Lowercase hex SHA-256 of the exact Markdown bytes.
    pub sha256: String,
    /// When the Hub stored the current Result.
    pub recorded_at_ms: i64,
}

/// One confirmed Artifact's display metadata. The bytes are downloaded separately.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactMetadata {
    pub id: String,
    /// Original filename for display; never a storage path.
    pub name: String,
    pub media_type: Option<String>,
    pub size_bytes: u64,
    /// Lowercase hex SHA-256 of the exact stored bytes.
    pub sha256: String,
    /// Optional source Round of the registration; absent means unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_round_number: Option<u32>,
}

/// One external Link: a URL and an optional display title. The Hub never fetches it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkMetadata {
    pub id: String,
    pub title: Option<String>,
    pub url: String,
    /// Optional source Round of the registration; absent means unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_round_number: Option<u32>,
}

/// `PUT /v1/worker/tasks/{taskId}/deliverable/artifacts/{artifactId}` request: register
/// the Artifact metadata and begin or resume its upload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactRegistrationRequest {
    pub name: String,
    pub media_type: Option<String>,
    pub size_bytes: u64,
    /// Lowercase hex SHA-256 of the exact file bytes.
    pub sha256: String,
    /// Optional source Round captured at local command acceptance; absent means unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_round_number: Option<u32>,
}

impl ArtifactRegistrationRequest {
    /// Validate the declared metadata without consulting stored state.
    pub fn validate(&self) -> Result<(), ArtifactValidationError> {
        validate_artifact_name(&self.name)?;
        if let Some(media_type) = &self.media_type {
            validate_media_type(media_type)?;
        }
        if self.size_bytes > MAX_ARTIFACT_BYTES {
            return Err(ArtifactValidationError::TooLarge);
        }
        if !is_lowercase_sha256(&self.sha256) {
            return Err(ArtifactValidationError::InvalidSha256);
        }
        if self.source_round_number == Some(0) {
            return Err(ArtifactValidationError::InvalidSourceRound);
        }
        Ok(())
    }
}

/// A publication receipt, returned only after content verification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactUploadReceipt {
    pub task_id: TaskId,
    pub artifact_id: String,
    pub confirmed: bool,
}

/// `PUT /v1/worker/tasks/{taskId}/deliverable/links/{linkId}` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LinkRegistrationRequest {
    pub title: Option<String>,
    pub url: String,
    /// Optional source Round captured at local command acceptance; absent means unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_round_number: Option<u32>,
}

impl LinkRegistrationRequest {
    /// Validate the URL and title without consulting stored state.
    pub fn validate(&self) -> Result<(), LinkValidationError> {
        validate_link_url(&self.url)?;
        if let Some(title) = &self.title {
            validate_link_title(title)?;
        }
        if self.source_round_number == Some(0) {
            return Err(LinkValidationError::InvalidSourceRound);
        }
        Ok(())
    }
}

/// Acknowledgement of a Link registration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkRegistrationReceipt {
    pub task_id: TaskId,
    pub link_id: String,
}

/// Whether `raw` is a valid opaque Artifact or Link ID: `[a-z][a-z0-9_-]{0,63}`.
pub fn is_deliverable_id(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_lowercase()
        && bytes.iter().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
}

/// Generate one opaque, path-safe Artifact ID of the form `art_<32 lowercase hex>`.
pub fn generate_artifact_id() -> String {
    format!("art_{:032x}", random_u128())
}

/// Generate one opaque, path-safe Link ID of the form `lnk_<32 lowercase hex>`.
pub fn generate_link_id() -> String {
    format!("lnk_{:032x}", random_u128())
}

fn random_u128() -> u128 {
    (u128::from(rand::random::<u64>()) << 64) | u128::from(rand::random::<u64>())
}

/// Whether `raw` is 64 lowercase hexadecimal characters.
pub fn is_lowercase_sha256(raw: &str) -> bool {
    raw.len() == 64
        && raw
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Whether `name` is an acceptable Artifact display basename: non-empty, at most
/// [`MAX_ARTIFACT_NAME_BYTES`], no separators or control characters, and not `.` or `..`.
pub fn is_valid_artifact_name(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_ARTIFACT_NAME_BYTES || name == "." || name == ".." {
        return false;
    }
    if name
        .chars()
        .any(|character| character == '/' || character == '\\' || character.is_control())
    {
        return false;
    }
    Path::new(name).file_name().and_then(|part| part.to_str()) == Some(name)
}

fn validate_artifact_name(name: &str) -> Result<(), ArtifactValidationError> {
    if is_valid_artifact_name(name) {
        Ok(())
    } else {
        Err(ArtifactValidationError::InvalidName)
    }
}

fn validate_media_type(media_type: &str) -> Result<(), ArtifactValidationError> {
    if media_type.len() > MAX_ARTIFACT_NAME_BYTES || media_type.chars().any(char::is_control) {
        return Err(ArtifactValidationError::InvalidMediaType);
    }
    Ok(())
}

fn validate_link_url(raw: &str) -> Result<(), LinkValidationError> {
    if raw.len() > MAX_LINK_URL_BYTES || raw.chars().any(char::is_control) {
        return Err(LinkValidationError::InvalidUrl);
    }
    let parsed = Url::parse(raw).map_err(|_| LinkValidationError::InvalidUrl)?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host().is_none() {
        return Err(LinkValidationError::InvalidUrl);
    }
    Ok(())
}

fn validate_link_title(title: &str) -> Result<(), LinkValidationError> {
    if title.chars().count() > MAX_LINK_TITLE_CHARS || title.chars().any(char::is_control) {
        return Err(LinkValidationError::InvalidTitle);
    }
    Ok(())
}

/// Rejection reasons for invalid Artifact registration metadata.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ArtifactValidationError {
    #[error("the Artifact name must be a display basename")]
    InvalidName,
    #[error("the Artifact media type is not valid")]
    InvalidMediaType,
    #[error("the Artifact exceeds the maximum size")]
    TooLarge,
    #[error("the Artifact sha256 must be 64 lowercase hex characters")]
    InvalidSha256,
    #[error("the source Round must be a positive number")]
    InvalidSourceRound,
}

/// Rejection reasons for invalid Link metadata.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LinkValidationError {
    #[error("the Link URL must be an absolute HTTP(S) URL")]
    InvalidUrl,
    #[error("the Link title is not valid")]
    InvalidTitle,
    #[error("the source Round must be a positive number")]
    InvalidSourceRound,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deliverable_projection_serializes_all_three_parts() {
        let deliverable = Deliverable {
            result: Some(DeliverableResult {
                markdown: "# Report".into(),
                sha256: "a".repeat(64),
                recorded_at_ms: 7,
            }),
            artifacts: vec![ArtifactMetadata {
                id: "art_1".into(),
                name: "report.pdf".into(),
                media_type: Some("application/pdf".into()),
                size_bytes: 10,
                sha256: "b".repeat(64),
                source_round_number: Some(1),
            }],
            links: vec![LinkMetadata {
                id: "lnk_1".into(),
                title: Some("PR".into()),
                url: "https://example.com/pr/1".into(),
                source_round_number: Some(2),
            }],
        };
        let value = serde_json::to_value(&deliverable).unwrap();
        assert!(value.get("summary").is_none(), "the Summary part is gone");
        assert_eq!(value["result"]["recordedAtMs"], 7);
        assert_eq!(value["artifacts"][0]["sizeBytes"], 10);
        assert_eq!(value["artifacts"][0]["sourceRoundNumber"], 1);
        assert_eq!(value["links"][0]["url"], "https://example.com/pr/1");
        assert_eq!(value["links"][0]["sourceRoundNumber"], 2);
    }

    #[test]
    fn empty_deliverable_has_one_shape() {
        let value = serde_json::to_value(Deliverable::default()).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "result": null, "artifacts": [], "links": []
            })
        );
    }

    #[test]
    fn artifact_ids_are_path_safe_and_not_filenames() {
        for id in [generate_artifact_id(), generate_link_id()] {
            assert!(is_deliverable_id(&id), "{id}");
            assert!(!id.contains('/'));
            assert!(!id.contains('.'));
        }
        assert!(!is_deliverable_id("../big"));
        assert!(!is_deliverable_id("Big"));
        assert!(!is_deliverable_id(""));
        assert!(is_deliverable_id("a"));
        assert!(is_deliverable_id(&"a".repeat(64)));
        assert!(!is_deliverable_id(&"a".repeat(65)));
    }

    #[test]
    fn artifact_registration_rejects_path_names_and_bad_metadata() {
        let base = |name: &str| ArtifactRegistrationRequest {
            name: name.into(),
            media_type: Some("application/pdf".into()),
            size_bytes: 1,
            sha256: "a".repeat(64),
            source_round_number: None,
        };
        assert!(base("report.pdf").validate().is_ok());
        for bad in ["../report.pdf", "a/b", "a\\b", "..", ".", "a\u{0}b"] {
            assert!(
                matches!(
                    base(bad).validate(),
                    Err(ArtifactValidationError::InvalidName)
                ),
                "{bad:?} must be rejected"
            );
        }
        let mut too_large = base("x");
        too_large.size_bytes = MAX_ARTIFACT_BYTES + 1;
        assert_eq!(too_large.validate(), Err(ArtifactValidationError::TooLarge));
        let mut bad_sha = base("x");
        bad_sha.sha256 = "A".repeat(64);
        assert_eq!(
            bad_sha.validate(),
            Err(ArtifactValidationError::InvalidSha256)
        );
        let mut bad_round = base("x");
        bad_round.source_round_number = Some(0);
        assert_eq!(
            bad_round.validate(),
            Err(ArtifactValidationError::InvalidSourceRound)
        );
    }

    #[test]
    fn link_registration_requires_absolute_http_urls() {
        let request = |url: &str| LinkRegistrationRequest {
            title: Some("PR".into()),
            url: url.into(),
            source_round_number: None,
        };
        assert!(request("https://example.com/pr/1").validate().is_ok());
        assert!(request("http://example.com").validate().is_ok());
        for bad in [
            "/relative",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "ftp://x",
        ] {
            assert_eq!(
                request(bad).validate(),
                Err(LinkValidationError::InvalidUrl)
            );
        }
        let mut long_title = request("https://example.com");
        long_title.title = Some("x".repeat(MAX_LINK_TITLE_CHARS + 1));
        assert_eq!(
            long_title.validate(),
            Err(LinkValidationError::InvalidTitle)
        );
        let mut bad_round = request("https://example.com");
        bad_round.source_round_number = Some(0);
        assert_eq!(
            bad_round.validate(),
            Err(LinkValidationError::InvalidSourceRound)
        );
    }
}
