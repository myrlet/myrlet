//! Direct Artifact and Link registration.

use std::path::Path;

use execution::stage_artifact;
use protocol::{generate_artifact_id, generate_link_id, TaskId};

use super::super::Env;
use super::setup::{local_record, open_store, report_error, setup_locked};
use crate::CliError;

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
    let bytes = std::fs::read(&staged.staged_path)
        .map_err(|error| CliError::Runtime(format!("could not read staged Artifact: {error}")))?;
    let metadata = protocol::ArtifactRegistrationRequest {
        name: staged.name,
        media_type: staged.media_type,
        size_bytes: staged.size_bytes,
        sha256: staged.sha256,
        source_round_number: record.open_round().map(|round| round.number),
    };
    let receipt = endpoint
        .reporter()
        .put_artifact(None, task_id, &artifact_id, &metadata, bytes.into())
        .await
        .map_err(report_error)?;
    let _ = std::fs::remove_file(&staged.staged_path);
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
