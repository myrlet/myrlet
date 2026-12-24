//! `download <task-id> <artifact-id> --output <path>` or
//! `download <task-id> --archive --output <path>`: fetch confirmed Task content.
//!
//! Artifact metadata comes from the full Task read, so the CLI verifies the exact confirmed
//! byte count and SHA-256. The raw archive response advertises its exact uncompressed byte
//! count and SHA-256 in `Content-Length` and `ETag`. Bytes stream into a private temporary
//! file beside the destination, and only a verified file is published, atomically and
//! without replacing an existing destination. Failed attempts leave neither a partial output
//! nor a temporary file.

use std::io::Write;
use std::path::{Path, PathBuf};

use client::Client;
use protocol::{ArchiveMetadata, ArtifactMetadata, TaskId, TaskReadResponse};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{parse_task_id, render, runtime};
use crate::args::{DownloadCommand, DownloadTarget};
use crate::output::{self, DownloadReceipt};
use crate::CliError;

/// One confirmed download source once any Task-detail metadata has been read.
enum Source {
    Artifact(ArtifactMetadata),
    Archive,
}

/// Download one confirmed Artifact or the raw Harness stdout archive and print the receipt.
pub(super) async fn execute<W: Write>(
    client: &Client,
    command: DownloadCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let DownloadCommand {
        task_id,
        target,
        output,
    } = command;
    let task_id = parse_task_id(&task_id)?;
    let destination = PathBuf::from(&output);
    if destination.exists() {
        return Err(CliError::Runtime(format!(
            "output path already exists: {}",
            display_path(&destination)
        )));
    }
    let (source, artifact_id) = match target {
        DownloadTarget::Artifact(artifact_id) => {
            let artifact = confirmed_artifact(client, &task_id, &artifact_id).await?;
            (Source::Artifact(artifact), Some(artifact_id))
        }
        DownloadTarget::Archive => (Source::Archive, None),
    };
    let (size_bytes, sha256) = fetch_and_publish(client, &task_id, &source, &destination).await?;
    let receipt = DownloadReceipt {
        task_id: task_id.as_str(),
        artifact_id: artifact_id.as_deref(),
        archive: matches!(source, Source::Archive),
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
    source: &Source,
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
    let (written, label, expected_size, expected_sha256) = match source {
        Source::Artifact(artifact) => {
            let written = client
                .download_artifact(task_id, &artifact.id, &mut file)
                .await
                .map_err(runtime)?;
            (
                written,
                "Artifact",
                artifact.size_bytes,
                artifact.sha256.clone(),
            )
        }
        Source::Archive => {
            let ArchiveMetadata {
                raw_length,
                raw_sha256,
            } = client
                .download_task_archive(task_id, &mut file)
                .await
                .map_err(runtime)?;
            (raw_length, "Task archive", raw_length, raw_sha256)
        }
    };
    file.flush().await.map_err(|error| {
        CliError::Runtime(format!(
            "failed to write {}: {error}",
            display_path(destination)
        ))
    })?;
    drop(file);

    let sha256 = verify(
        written,
        expected_size,
        &expected_sha256,
        temporary.path(),
        label,
    )
    .await?;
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
    written: u64,
    expected_size: u64,
    expected_sha256: &str,
    path: &Path,
    label: &str,
) -> Result<String, CliError> {
    if written != expected_size {
        return Err(CliError::Runtime(format!(
            "the downloaded {label} failed verification: received {written} bytes, expected {expected_size}"
        )));
    }
    let sha256 = hash_file(path).await?;
    if sha256 != expected_sha256 {
        return Err(CliError::Runtime(format!(
            "the downloaded {label} failed verification: SHA-256 does not match the confirmed \
             metadata"
        )));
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
    Ok(protocol::hex_lower(hasher.finalize()))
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
