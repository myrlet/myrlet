//! Read-only, fail-closed watch over the single Harness-authored Progress file. The Worker
//! creates `worker/tasks/<taskId>/` but never creates, writes, or edits `progress.json`.
//!
//! A reading is one of five observations, and the distinction drives reconciliation: a
//! missing file, an unsafe/invalid write, an unchanged valid snapshot, or a valid snapshot.
//! File validation and normalization are owned by the protocol crate, so the same bytes
//! always yield the same ordered steps and digest regardless of formatting or member order.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use myrlet_protocol::progress::{
    ProgressFileDocument, ProgressValidationError, MAX_PROGRESS_FILE_BYTES,
};
use sha2::{Digest, Sha256};

/// One Worker-side reading of the Progress file.
///
/// A missing file, a malformed/partial/oversized write, and an unsafe file (symlinked,
/// group/world-accessible, or not a regular file) are all distinct from change: none of
/// them replaces the latest accepted snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalProgress {
    /// The Harness has not written Progress.
    Absent,
    /// The file exists but could not be read safely or is not a valid report.
    Invalid(ProgressReadError),
    /// A valid report.
    Report(ProgressSnapshot),
}

/// One validated, normalized Progress snapshot plus its canonical digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressSnapshot {
    pub document: ProgressFileDocument,
    /// Lowercase hex SHA-256 over the canonical known-field bytes.
    pub sha256: String,
    /// The canonical bytes that were digested, also the wire body.
    pub canonical: Vec<u8>,
}

impl LocalProgress {
    /// Whether the reading is a valid report, i.e. worth a reconciliation attempt.
    pub fn has_report(&self) -> bool {
        matches!(self, Self::Report(_))
    }
}

impl ProgressSnapshot {
    /// Digest one normalized document, as the Worker stores and compares it.
    pub fn of(document: &ProgressFileDocument) -> Result<Self, ProgressValidationError> {
        let canonical = document.canonical_bytes()?;
        Ok(Self {
            sha256: hex_digest(&canonical),
            canonical,
            document: document.clone(),
        })
    }
}

/// Why a Progress file could not be read as a valid snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgressReadError {
    /// Unreadable, symlinked, group/world-accessible, or not a regular file.
    Unsafe(String),
    /// A malformed, oversized, non-UTF-8, or invalid document.
    Invalid(String),
}

impl std::fmt::Display for ProgressReadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsafe(reason) => write!(formatter, "progress file is unsafe: {reason}"),
            Self::Invalid(error) => write!(formatter, "{error}"),
        }
    }
}

/// Read the current Progress file and classify it. Never creates or writes the file.
///
/// The file is opened `O_NOFOLLOW` from a private parent directory and must be a private
/// regular file, so a swapped symlink or a widened mode can never be read. A writer still
/// appending is detected by comparing the length and modification time around the read, so
/// a torn prefix is never relayed as a snapshot; the next read observes the settled file.
pub fn read_local_progress(path: &Path) -> LocalProgress {
    if path.parent().is_none() {
        return LocalProgress::Invalid(ProgressReadError::Unsafe("no parent directory".into()));
    }
    let read = || -> io::Result<Option<Vec<u8>>> {
        let file = open_progress(path)?;
        let before = file.metadata()?;
        if !before.is_file() || before.len() > MAX_PROGRESS_FILE_BYTES as u64 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut bytes = Vec::with_capacity(before.len() as usize);
        (&file)
            .take(MAX_PROGRESS_FILE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        let after = file.metadata()?;
        let stable = bytes.len() as u64 == before.len() && unchanged(&before, &after);
        if bytes.len() > MAX_PROGRESS_FILE_BYTES || !stable {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Some(bytes))
    };
    match read() {
        Ok(Some(bytes)) => match ProgressFileDocument::parse_bounded(&bytes) {
            Ok(document) => match ProgressSnapshot::of(&document) {
                Ok(snapshot) => LocalProgress::Report(snapshot),
                Err(error) => LocalProgress::Invalid(ProgressReadError::Invalid(error.to_string())),
            },
            Err(error) => LocalProgress::Invalid(ProgressReadError::Invalid(error.to_string())),
        },
        Ok(None) => LocalProgress::Absent,
        Err(error) if error.kind() == io::ErrorKind::NotFound => LocalProgress::Absent,
        Err(error) => {
            tracing::debug!(%error, path = %path.display(), "progress file could not be read");
            LocalProgress::Invalid(ProgressReadError::Unsafe(error.to_string()))
        }
    }
}

#[cfg(unix)]
fn open_progress(path: &Path) -> io::Result<File> {
    use rustix::fs::{open, openat, Mode, OFlags};
    use std::os::unix::fs::PermissionsExt;

    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let dir = File::from(open(
        path.parent().ok_or(io::ErrorKind::InvalidInput)?,
        flags | OFlags::DIRECTORY,
        Mode::empty(),
    )?);
    if dir.metadata()?.permissions().mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let file = File::from(openat(
        &dir,
        path.file_name().ok_or(io::ErrorKind::InvalidInput)?,
        flags | OFlags::NONBLOCK,
        Mode::empty(),
    )?);
    if file.metadata()?.permissions().mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

#[cfg(not(unix))]
fn open_progress(path: &Path) -> io::Result<File> {
    myrlet_protocol::paths::verify_private_file(path).map_err(io::Error::other)?;
    File::open(path)
}

/// Whether two `fstat` readings describe the same file state.
fn unchanged(before: &std::fs::Metadata, after: &std::fs::Metadata) -> bool {
    before.len() == after.len() && before.modified().ok() == after.modified().ok()
}

/// Lowercase hex SHA-256 of the exact bytes.
pub fn hex_digest(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}
