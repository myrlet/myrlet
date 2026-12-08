//! `download <task-id> <artifact-id> --output <path>`: fetch one confirmed Artifact.
//!
//! Metadata comes from the full Task read, so the CLI verifies the exact confirmed byte
//! count and SHA-256. Bytes stream into a private temporary file beside the destination,
//! and only a verified file is published, atomically and without replacing an existing
//! destination. Failed attempts leave neither a partial output nor a temporary file.

use std::io::Write;
use std::path::{Path, PathBuf};

use myrlet_client::Client;
use myrlet_protocol::{ArtifactMetadata, TaskId, TaskReadResponse};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{render, runtime};
use crate::args::DownloadCommand;
use crate::output::{self, DownloadReceipt};
use crate::CliError;

/// Download one confirmed Artifact and print the verified receipt.
pub(super) async fn execute<W: Write>(
    client: &Client,
    command: DownloadCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let DownloadCommand {
        task_id,
        artifact_id,
        output,
    } = command;
    let task_id = TaskId::new(task_id);
    let artifact = confirmed_artifact(client, &task_id, &artifact_id).await?;
    let destination = PathBuf::from(&output);
    if destination.exists() {
        return Err(CliError::Runtime(format!(
            "output path already exists: {}",
            display_path(&destination)
        )));
    }
    let (size_bytes, sha256) =
        fetch_and_publish(client, &task_id, &artifact_id, &artifact, &destination).await?;
    let receipt = DownloadReceipt {
        task_id: task_id.as_str(),
        artifact_id: &artifact_id,
        output: &output,
        size_bytes,
        sha256: &sha256,
    };
    render(stdout, &receipt, json, |out| {
        output::download_receipt(out, &receipt)
    })
}

/// Reuse the confirmed Artifact metadata in the Task detail projection.
async fn confirmed_artifact(
    client: &Client,
    task_id: &TaskId,
    artifact_id: &str,
) -> Result<ArtifactMetadata, CliError> {
    let read = client.get_task(task_id).await.map_err(runtime)?;
    let record = match read {
        TaskReadResponse::Full { task, .. } => task,
        TaskReadResponse::Related { .. } => {
            return Err(CliError::Runtime(format!(
                "Task {task_id} is readable only as a one-hop summary; a full read is required \
                 to download its Artifact"
            )))
        }
    };
    record
        .deliverable
        .artifacts
        .into_iter()
        .find(|artifact| artifact.id == artifact_id)
        .ok_or_else(|| {
            CliError::Runtime(format!(
                "no confirmed Artifact {artifact_id:?} on Task {task_id}"
            ))
        })
}

/// Stream the bytes to a private temporary file, verify them, then publish atomically.
async fn fetch_and_publish(
    client: &Client,
    task_id: &TaskId,
    artifact_id: &str,
    artifact: &ArtifactMetadata,
    destination: &Path,
) -> Result<(u64, String), CliError> {
    let temporary = tempfile::Builder::new()
        .prefix(".myrlet-download-")
        .tempfile_in(parent_directory(destination))
        .map_err(|error| {
            CliError::Runtime(format!(
                "failed to create a temporary file beside {}: {error}",
                display_path(destination)
            ))
        })?;
    let mut file = tokio::fs::File::from_std(temporary.as_file().try_clone().map_err(|error| {
        CliError::Runtime(format!(
            "failed to prepare {}: {error}",
            display_path(destination)
        ))
    })?);
    let written = client
        .download_artifact(task_id, artifact_id, &mut file)
        .await
        .map_err(runtime)?;
    file.flush().await.map_err(|error| {
        CliError::Runtime(format!(
            "failed to write {}: {error}",
            display_path(destination)
        ))
    })?;
    drop(file);

    let sha256 = verify(artifact, written, temporary.path()).await?;
    temporary.persist_noclobber(destination).map_err(|error| {
        if error.error.kind() == std::io::ErrorKind::AlreadyExists {
            CliError::Runtime(format!(
                "output path already exists: {}",
                display_path(destination)
            ))
        } else {
            CliError::Runtime(format!(
                "failed to publish {}: {}",
                display_path(destination),
                error.error
            ))
        }
    })?;
    Ok((written, sha256))
}

/// Require the streamed byte count and SHA-256 to match the confirmed metadata.
async fn verify(
    artifact: &ArtifactMetadata,
    written: u64,
    path: &Path,
) -> Result<String, CliError> {
    if written != artifact.size_bytes {
        return Err(CliError::Runtime(format!(
            "the downloaded Artifact failed verification: received {written} bytes, expected {}",
            artifact.size_bytes
        )));
    }
    let sha256 = hash_file(path).await?;
    if sha256 != artifact.sha256 {
        return Err(CliError::Runtime(
            "the downloaded Artifact failed verification: SHA-256 does not match the confirmed \
             metadata"
                .to_string(),
        ));
    }
    Ok(sha256)
}

/// Hash the completed temporary file without loading it all into memory.
async fn hash_file(path: &Path) -> Result<String, CliError> {
    let mut file = tokio::fs::File::open(path).await.map_err(|error| {
        CliError::Runtime(format!("failed to read the temporary download: {error}"))
    })?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).await.map_err(|error| {
            CliError::Runtime(format!("failed to read the temporary download: {error}"))
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(myrlet_protocol::hex_lower(hasher.finalize()))
}

/// The directory the temporary file must share with the destination for an atomic publish.
fn parent_directory(destination: &Path) -> &Path {
    match destination.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

/// Render a user-supplied path safely in a diagnostic.
fn display_path(path: &Path) -> String {
    output::sanitize_terminal(&path.display().to_string())
}
