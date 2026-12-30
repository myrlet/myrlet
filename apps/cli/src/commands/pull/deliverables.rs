//! Direct Artifact and Link registration.

use std::path::{Path, PathBuf};

use execution::stage_artifact;
use protocol::{generate_artifact_id, generate_link_id, TaskId};

use super::super::Env;
use super::setup::{local_record, open_store, report_error, setup_locked};
use crate::CliError;

/// Removes the direct-mode staging copy on every exit path.
struct StagedCleanup {
    path: PathBuf,
}

impl StagedCleanup {
    fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl Drop for StagedCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Stage and upload one Artifact directly to the Hub.
pub(crate) async fn attach(
    env: &Env<'_>,
    task_id: &TaskId,
    path: &str,
) -> Result<protocol::ArtifactUploadReceipt, CliError> {
    let (_lock, home, endpoint) = setup_locked(env)?;
    let store = open_store(&home)?;
    let record = local_record(&store, task_id)?;
    let artifact_id = generate_artifact_id();
    let staged = stage_artifact(Path::new(path), &record.task_dir, &artifact_id)
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    let cleanup = StagedCleanup::new(staged.staged_path.clone());
    let file = protocol::open_private_read(&cleanup.path)
        .map_err(|error| CliError::Runtime(format!("could not open staged Artifact: {error}")))?;
    let body = tokio::fs::File::from_std(file);
    let metadata = protocol::ArtifactRegistrationRequest {
        name: staged.name,
        media_type: staged.media_type,
        size_bytes: staged.size_bytes,
        sha256: staged.sha256,
        source_round_number: record.open_round().map(|round| round.number),
    };
    let receipt = endpoint
        .reporter()
        .put_artifact(None, task_id, &artifact_id, &metadata, body.into())
        .await
        .map_err(report_error)?;
    Ok(receipt)
}

/// Register one external Link directly on the Hub.
pub(crate) async fn link(
    env: &Env<'_>,
    task_id: &TaskId,
    url: &str,
    title: Option<String>,
) -> Result<protocol::LinkRegistrationReceipt, CliError> {
    let (_lock, home, endpoint) = setup_locked(env)?;
    let store = open_store(&home)?;
    let record = local_record(&store, task_id)?;
    let link_id = generate_link_id();
    let request = protocol::LinkRegistrationRequest {
        title,
        url: url.to_owned(),
        source_round_number: record.open_round().map(|round| round.number),
    };
    request
        .validate()
        .map_err(|error| CliError::Usage(error.to_string()))?;
    endpoint
        .reporter()
        .put_link(None, task_id, &link_id, &request)
        .await
        .map_err(report_error)
}
