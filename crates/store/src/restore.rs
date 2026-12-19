//! Offline Hub restore (`myrlet restore --local --input <backup.tar.gz> --target <hub-dir>`).
//!
//! Restore runs against a stopped Hub's directory. The archive is fully verified against its
//! `manifest.json` and the restored SQLite database is checked before any destination file is
//! replaced. The target lock is held while installing so a Hub cannot start concurrently.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use flate2::read::GzDecoder;
use protocol::{ensure_private_dir, hex_lower, InstanceLock, LockError};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use tar::Archive;

use crate::backup::Manifest;

const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
const COPY_BUFFER_BYTES: usize = 64 * 1024;

/// Restore-specific failures with operator-safe messages.
#[derive(Debug, thiserror::Error)]
pub enum RestoreError {
    #[error("the restore input and target paths must be absolute")]
    RelativePath,
    #[error("the restore target path is not usable: {0}")]
    InvalidTarget(String),
    #[error("the restore target {0:?} is not empty; pass --force to replace its contents")]
    TargetNotEmpty(PathBuf),
    #[error("refusing to restore while the Hub lock is held: {0}")]
    HubLocked(String),
    #[error("the restore target lock could not be checked: {0}")]
    Lock(String),
    #[error("the backup archive is invalid: {0}")]
    InvalidArchive(String),
    #[error("the backup archive contains an unsafe path: {0}")]
    UnsafePath(String),
    #[error("the backup manifest is missing")]
    ManifestMissing,
    #[error("the backup manifest is invalid: {0}")]
    ManifestInvalid(String),
    #[error("the backup manifest format version {0} is not supported")]
    UnsupportedFormat(u32),
    #[error("the archived file {0} does not match the manifest")]
    DigestMismatch(String),
    #[error("the restored Hub database failed verification: {0}")]
    Database(String),
    #[error("I/O error during restore: {0}")]
    Io(#[from] std::io::Error),
    #[error("path safety error during restore: {0}")]
    Path(#[from] protocol::PathError),
}

impl From<rusqlite::Error> for RestoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error.to_string())
    }
}

/// The compact result of one completed restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreSummary {
    pub input: String,
    pub target: String,
    pub files: u32,
    pub bytes: u64,
}

struct ExtractedFile {
    size: u64,
    sha256: String,
}

/// Verify and restore `input` into the stopped Hub directory `target`.
pub fn restore_backup(
    input: &Path,
    target: &Path,
    force: bool,
) -> Result<RestoreSummary, RestoreError> {
    if !input.is_absolute() || !target.is_absolute() {
        return Err(RestoreError::RelativePath);
    }
    validate_target_path(target)?;
    let parent = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| RestoreError::InvalidTarget("target has no parent directory".into()))?;
    match fs::symlink_metadata(parent) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => {
            return Err(RestoreError::InvalidTarget(
                "the target parent is not a directory".into(),
            ))
        }
        Err(error) => {
            return Err(RestoreError::InvalidTarget(format!(
                "the target parent is not available: {error}"
            )))
        }
    }
    let target_exists = match fs::symlink_metadata(target) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(RestoreError::InvalidTarget(
                    "the target must be a non-symlink directory".into(),
                ));
            }
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(RestoreError::Io(error)),
    };
    if target_exists {
        let empty = fs::read_dir(target)?.next().transpose()?.is_none();
        if !empty && !force {
            return Err(RestoreError::TargetNotEmpty(target.to_path_buf()));
        }
        if fs::symlink_metadata(target.join("hub.lock")).is_ok() {
            check_lock_not_held(target)?;
        }
    }

    let staging = {
        use std::os::unix::fs::PermissionsExt;
        tempfile::Builder::new()
            .prefix(".myrlet-restore-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(parent)?
    };
    let extracted = extract_and_verify(input, staging.path())?;
    verify_database(&staging.path().join("hub.sqlite"))?;
    remove_sqlite_sidecars(&staging.path().join("hub.sqlite"))?;

    ensure_private_dir(target)?;
    let lock = InstanceLock::acquire(&target.join("hub.lock")).map_err(lock_error)?;
    if !force {
        let has_other_entries = fs::read_dir(target)?.any(|entry| {
            entry
                .map(|entry| entry.file_name() != "hub.lock")
                .unwrap_or(true)
        });
        if has_other_entries {
            return Err(RestoreError::TargetNotEmpty(target.to_path_buf()));
        }
    } else {
        clear_target_except_lock(target)?;
    }
    install_staged(staging.path(), target)?;
    drop(lock);

    Ok(RestoreSummary {
        input: input.to_string_lossy().into_owned(),
        target: target.to_string_lossy().into_owned(),
        files: u32::try_from(extracted.len()).unwrap_or(u32::MAX),
        bytes: extracted.values().map(|file| file.size).sum(),
    })
}

fn validate_target_path(target: &Path) -> Result<(), RestoreError> {
    if !target.is_absolute() {
        return Err(RestoreError::RelativePath);
    }
    if target
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(RestoreError::InvalidTarget(
            "the target must not contain `..` components".into(),
        ));
    }
    if target.file_name().is_none() {
        return Err(RestoreError::InvalidTarget(
            "the target must name a Hub directory".into(),
        ));
    }
    Ok(())
}

fn check_lock_not_held(target: &Path) -> Result<(), RestoreError> {
    let lock = InstanceLock::acquire(&target.join("hub.lock")).map_err(lock_error)?;
    drop(lock);
    Ok(())
}

fn lock_error(error: LockError) -> RestoreError {
    match error {
        LockError::HeldBy { .. } | LockError::Held { .. } => {
            RestoreError::HubLocked(error.to_string())
        }
        other => RestoreError::Lock(other.to_string()),
    }
}

fn extract_and_verify(
    input: &Path,
    staging: &Path,
) -> Result<BTreeMap<String, ExtractedFile>, RestoreError> {
    let file = File::open(input)?;
    let decoder = GzDecoder::new(file);
    let mut archive = Archive::new(decoder);
    let mut manifest_bytes: Option<Vec<u8>> = None;
    let mut extracted = BTreeMap::new();

    for entry in archive.entries()? {
        let mut entry = entry?;
        if !entry.header().entry_type().is_file() {
            return Err(RestoreError::InvalidArchive(
                "only regular file entries are allowed".into(),
            ));
        }
        let path = entry
            .path()
            .map_err(|error| RestoreError::InvalidArchive(error.to_string()))?
            .to_str()
            .ok_or_else(|| RestoreError::UnsafePath("<non-UTF-8 path>".into()))?
            .to_string();
        if path == "manifest.json" {
            if manifest_bytes.is_some() {
                return Err(RestoreError::ManifestInvalid(
                    "the archive contains more than one manifest.json".into(),
                ));
            }
            let mut bytes = Vec::new();
            entry
                .by_ref()
                .take(MAX_MANIFEST_BYTES + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_MANIFEST_BYTES {
                return Err(RestoreError::ManifestInvalid(
                    "the manifest exceeds the size bound".into(),
                ));
            }
            manifest_bytes = Some(bytes);
            continue;
        }
        validate_archive_path(&path)?;
        if extracted.contains_key(&path) {
            return Err(RestoreError::InvalidArchive(format!(
                "duplicate archive entry {path}"
            )));
        }
        let staged_path = staging.join(&path);
        create_staged_parents(staging, &staged_path)?;
        let (size, sha256) = write_staged_entry(&mut entry, &staged_path)?;
        extracted.insert(path, ExtractedFile { size, sha256 });
    }

    let manifest_bytes = manifest_bytes.ok_or(RestoreError::ManifestMissing)?;
    let manifest: Manifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| RestoreError::ManifestInvalid(error.to_string()))?;
    if manifest.format_version != 1 {
        return Err(RestoreError::UnsupportedFormat(manifest.format_version));
    }
    let mut listed = BTreeMap::new();
    for file in &manifest.files {
        validate_archive_path(&file.path)?;
        if listed.insert(file.path.as_str(), file).is_some() {
            return Err(RestoreError::ManifestInvalid(format!(
                "duplicate manifest path {}",
                file.path
            )));
        }
        let extracted_file = extracted.get(&file.path).ok_or_else(|| {
            RestoreError::ManifestInvalid(format!("manifest lists missing file {}", file.path))
        })?;
        if extracted_file.size != file.size_bytes {
            return Err(RestoreError::DigestMismatch(file.path.clone()));
        }
        if extracted_file.sha256 != file.sha256 {
            return Err(RestoreError::DigestMismatch(file.path.clone()));
        }
    }
    if listed.len() != extracted.len() {
        let extra = extracted
            .keys()
            .find(|path| !listed.contains_key(path.as_str()))
            .cloned()
            .unwrap_or_default();
        return Err(RestoreError::ManifestInvalid(format!(
            "archive entry {extra} is not listed in the manifest"
        )));
    }
    if !listed.contains_key("hub.sqlite") {
        return Err(RestoreError::ManifestInvalid(
            "the manifest does not list hub.sqlite".into(),
        ));
    }
    Ok(extracted)
}

/// Archive paths are relative to `$MYRLET_HOME/hub/` and limited to the Hub backup layout.
fn validate_archive_path(path: &str) -> Result<(), RestoreError> {
    if path.is_empty()
        || path.starts_with('/')
        || path.ends_with('/')
        || path.contains('\\')
        || path.contains('\0')
    {
        return Err(RestoreError::UnsafePath(path.to_string()));
    }
    let segments: Vec<&str> = path.split('/').collect();
    if segments
        .iter()
        .any(|segment| segment.is_empty() || *segment == "." || *segment == "..")
    {
        return Err(RestoreError::UnsafePath(path.to_string()));
    }
    if segments
        .iter()
        .any(|segment| segment.starts_with(".myrlet-upload-"))
    {
        return Err(RestoreError::UnsafePath(path.to_string()));
    }
    let allowed = match segments.as_slice() {
        ["hub.sqlite"] | ["hub.yaml"] => true,
        ["archives", rest @ ..] if !rest.is_empty() => true,
        ["artifacts", rest @ ..] if rest.len() >= 2 => true,
        _ => false,
    };
    if !allowed {
        return Err(RestoreError::UnsafePath(path.to_string()));
    }
    Ok(())
}

fn create_staged_parents(staging: &Path, staged_path: &Path) -> Result<(), RestoreError> {
    let relative = staged_path
        .strip_prefix(staging)
        .map_err(|_| RestoreError::UnsafePath(staged_path.to_string_lossy().into_owned()))?;
    let mut current = staging.to_path_buf();
    if let Some(parent) = relative.parent() {
        for component in parent.components() {
            let Component::Normal(part) = component else {
                return Err(RestoreError::UnsafePath(
                    relative.to_string_lossy().into_owned(),
                ));
            };
            current.push(part);
            ensure_private_dir(&current)?;
        }
    }
    Ok(())
}

fn write_staged_entry<R: Read>(
    reader: &mut R,
    staged_path: &Path,
) -> Result<(u64, String), RestoreError> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true).mode(0o600);
    let mut file = options.open(staged_path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; COPY_BUFFER_BYTES];
    let mut size = 0u64;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read])?;
        hasher.update(&buffer[..read]);
        size += read as u64;
    }
    file.sync_all()?;
    Ok((size, hex_lower(hasher.finalize())))
}

fn verify_database(path: &Path) -> Result<(), RestoreError> {
    let connection = Connection::open(path)?;
    let mode: String = connection.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(RestoreError::Database(format!(
            "PRAGMA journal_mode returned {mode:?}, expected wal"
        )));
    }
    let mut statement = connection.prepare("PRAGMA integrity_check")?;
    let results: Vec<String> = statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    if results.len() != 1 || results[0] != "ok" {
        return Err(RestoreError::Database(format!(
            "PRAGMA integrity_check failed: {}",
            results.join("; ")
        )));
    }
    let _ = connection.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
        let _ = row.get::<_, i64>(0)?;
        Ok(())
    });
    Ok(())
}

fn remove_sqlite_sidecars(database: &Path) -> Result<(), RestoreError> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = database.as_os_str().to_owned();
        sidecar.push(suffix);
        match fs::remove_file(Path::new(&sidecar)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(RestoreError::Io(error)),
        }
    }
    Ok(())
}

fn clear_target_except_lock(target: &Path) -> Result<(), RestoreError> {
    for entry in fs::read_dir(target)? {
        let entry = entry?;
        if entry.file_name() == "hub.lock" {
            continue;
        }
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.is_dir() {
            fs::remove_dir_all(&path)?;
        } else {
            fs::remove_file(&path)?;
        }
    }
    Ok(())
}

fn install_staged(staging: &Path, target: &Path) -> Result<(), RestoreError> {
    for entry in fs::read_dir(staging)? {
        let entry = entry?;
        let destination = target.join(entry.file_name());
        fs::rename(entry.path(), destination)?;
    }
    File::open(target)?.sync_all()?;
    Ok(())
}
