//! Private staging of explicitly registered Artifact files (`deliverables.md`).
//!
//! The Harness names a local file; the Worker validates that it is a readable regular file
//! and not a symlink, then copies it into `worker/tasks/<taskId>/artifacts/<artifactId>` and
//! records the exact length and SHA-256. The copy is what the upload retries from, so a
//! later change or removal of the original source cannot affect the registered Artifact.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use protocol::{
    ensure_private_dir, hex_lower, is_deliverable_id, is_valid_artifact_name, MAX_ARTIFACT_BYTES,
};
use sha2::{Digest, Sha256};

/// One validated, privately staged Artifact ready to register with the Hub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedArtifact {
    /// Original display filename only.
    pub name: String,
    pub media_type: Option<String>,
    pub size_bytes: u64,
    /// Lowercase hex SHA-256 of the exact staged bytes.
    pub sha256: String,
    /// `worker/tasks/<taskId>/artifacts/<artifactId>`.
    pub staged_path: PathBuf,
}

/// Why a local source cannot become an Artifact.
#[derive(Debug, thiserror::Error)]
pub enum StagingError {
    #[error("the Artifact path must name a readable regular file, not a symlink or directory")]
    UnsafeSource,
    #[error("the Artifact filename is not a valid display basename")]
    InvalidName,
    #[error("the Artifact exceeds the maximum size")]
    TooLarge,
    #[error("the Artifact ID is not valid")]
    InvalidId,
    #[error("I/O error at {path:?}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

fn io_error(path: &Path, source: std::io::Error) -> StagingError {
    StagingError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Copy one local file into the Task's private Artifact staging directory.
///
/// The source is opened with `O_NOFOLLOW` after a non-symlink, regular-file check, so the
/// bytes read are exactly the file the Worker validated.
pub fn stage_artifact(
    source: &Path,
    task_dir: &Path,
    artifact_id: &str,
) -> Result<StagedArtifact, StagingError> {
    if !is_deliverable_id(artifact_id) {
        return Err(StagingError::InvalidId);
    }
    let name = source
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| is_valid_artifact_name(name))
        .ok_or(StagingError::InvalidName)?
        .to_string();

    let metadata = std::fs::symlink_metadata(source).map_err(|source_error| {
        if source_error.kind() == std::io::ErrorKind::NotFound {
            StagingError::UnsafeSource
        } else {
            io_error(source, source_error)
        }
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(StagingError::UnsafeSource);
    }

    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut input = options
        .open(source)
        .map_err(|error| io_error(source, error))?;
    let opened = input.metadata().map_err(|error| io_error(source, error))?;
    if !opened.is_file() {
        return Err(StagingError::UnsafeSource);
    }

    let paths = crate::task_store::TaskPaths::new(task_dir);
    let artifacts_dir = paths.artifacts_dir();
    ensure_private_dir(&artifacts_dir)
        .map_err(|error| io_error(&artifacts_dir, std::io::Error::other(error.to_string())))?;
    let staged_path = paths.artifact_path(artifact_id);
    let media_type = media_type_for(&name);
    let mut output = create_private(&staged_path)?;

    let mut hasher = Sha256::new();
    let mut size_bytes = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = match input.read(&mut buffer) {
            Ok(read) => read,
            Err(error) => {
                let _ = std::fs::remove_file(&staged_path);
                return Err(io_error(source, error));
            }
        };
        if read == 0 {
            break;
        }
        size_bytes = size_bytes.saturating_add(read as u64);
        if size_bytes > MAX_ARTIFACT_BYTES {
            let _ = std::fs::remove_file(&staged_path);
            return Err(StagingError::TooLarge);
        }
        hasher.update(&buffer[..read]);
        if let Err(error) = output.write_all(&buffer[..read]) {
            let _ = std::fs::remove_file(&staged_path);
            return Err(io_error(&staged_path, error));
        }
    }
    if let Err(error) = output.sync_all() {
        let _ = std::fs::remove_file(&staged_path);
        return Err(io_error(&staged_path, error));
    }
    drop(output);

    if let Err(error) = sync_dir(&artifacts_dir) {
        let _ = std::fs::remove_file(&staged_path);
        return Err(error);
    }

    Ok(StagedArtifact {
        name,
        media_type,
        size_bytes,
        sha256: hex_lower(hasher.finalize()),
        staged_path,
    })
}

fn create_private(path: &Path) -> Result<std::fs::File, StagingError> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // The staging name is deterministic; never follow a planted symlink at that path.
        options.custom_flags(libc::O_NOFOLLOW).mode(0o600);
    }
    let file = options.open(path).map_err(|error| io_error(path, error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|error| io_error(path, error))?;
    }
    Ok(file)
}

fn sync_dir(dir: &Path) -> Result<(), StagingError> {
    std::fs::File::open(dir)
        .and_then(|handle| handle.sync_all())
        .map_err(|error| io_error(dir, error))
}

/// A best-effort media-type hint from the display filename; never authoritative.
fn media_type_for(name: &str) -> Option<String> {
    let extension = Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())?
        .to_ascii_lowercase();
    let media = match extension.as_str() {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "json" => "application/json",
        "txt" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "xml" => "application/xml",
        "yaml" | "yml" => "application/yaml",
        "zip" => "application/zip",
        "gz" => "application/gzip",
        "tar" => "application/x-tar",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        _ => return None,
    };
    Some(media.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task_dir() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        let task = dir.path().join("task_1");
        ensure_private_dir(&task).expect("task dir");
        dir
    }

    #[test]
    fn stages_the_exact_bytes_and_rejects_symlinks() {
        let dir = task_dir();
        let source = dir.path().join("report.md");
        std::fs::write(&source, b"# Report\n").unwrap();
        let staged =
            stage_artifact(&source, &dir.path().join("task_1"), "art_0123").expect("stage");
        assert_eq!(staged.name, "report.md");
        assert!(stage_artifact(&source, &dir.path().join("task_1"), "art_0123").is_err());
        assert_eq!(staged.media_type.as_deref(), Some("text/markdown"));
        assert_eq!(staged.size_bytes, 9);
        assert_eq!(
            staged.sha256,
            protocol::hex_lower(Sha256::digest(b"# Report\n"))
        );
        assert_eq!(std::fs::read(&staged.staged_path).unwrap(), b"# Report\n");

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&source, dir.path().join("link.md")).unwrap();
            assert!(matches!(
                stage_artifact(
                    &dir.path().join("link.md"),
                    &dir.path().join("task_1"),
                    "art_2"
                ),
                Err(StagingError::UnsafeSource)
            ));
        }
    }

    #[test]
    fn stages_an_empty_file_with_the_empty_digest() {
        let dir = task_dir();
        let source = dir.path().join("empty.txt");
        std::fs::write(&source, b"").unwrap();
        let staged =
            stage_artifact(&source, &dir.path().join("task_1"), "art_empty").expect("stage");
        assert_eq!(staged.name, "empty.txt");
        assert_eq!(staged.size_bytes, 0);
        assert_eq!(staged.sha256, protocol::sha256_hex(b""));
        assert_eq!(std::fs::read(&staged.staged_path).unwrap(), b"");
    }

    #[test]
    fn staged_copy_is_private_and_remains_independent_of_the_source() {
        let dir = task_dir();
        let task = dir.path().join("task_1");
        let source = dir.path().join("report.txt");
        std::fs::write(&source, b"original bytes").unwrap();
        let staged = stage_artifact(&source, &task, "art_private").expect("stage");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(task.join("artifacts"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
            assert_eq!(
                std::fs::metadata(&staged.staged_path)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }

        std::fs::write(&source, b"changed bytes").unwrap();
        std::fs::remove_file(&source).unwrap();
        assert_eq!(
            std::fs::read(&staged.staged_path).unwrap(),
            b"original bytes"
        );
        assert_eq!(staged.sha256, protocol::sha256_hex(b"original bytes"));
    }

    #[test]
    fn a_missing_source_leaves_no_staging_directory() {
        let dir = task_dir();
        let task = dir.path().join("task_1");
        let missing = dir.path().join("missing.bin");
        assert!(matches!(
            stage_artifact(&missing, &task, "art_missing"),
            Err(StagingError::UnsafeSource)
        ));
        assert!(!task.join("artifacts").exists());
    }

    #[test]
    fn rejects_invalid_ids_names_and_directories() {
        let dir = task_dir();
        let source = dir.path().join("x.bin");
        std::fs::write(&source, b"x").unwrap();
        assert!(matches!(
            stage_artifact(&source, &dir.path().join("task_1"), "../escape"),
            Err(StagingError::InvalidId)
        ));
        assert!(matches!(
            stage_artifact(
                &dir.path().join("task_1"),
                &dir.path().join("task_1"),
                "art_1"
            ),
            Err(StagingError::UnsafeSource) | Err(StagingError::InvalidName)
        ));
    }
}
