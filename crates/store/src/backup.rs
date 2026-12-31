//! Consistent online Hub backups (`myrlet backup --local --output <path.tar.gz>`).
//!
//! The SQLite copy uses the Online Backup API against a separate read-only connection, so a
//! live Hub keeps writing in WAL mode while the snapshot runs. The archive contains the
//! snapshot plus `hub.yaml`, `archives/`, and `artifacts/`, with a `manifest.json` recording
//! the creation time and each archived file's size and SHA-256. `admin.sock` and `hub.lock`
//! are never archived.

use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use flate2::write::GzEncoder;
use flate2::Compression;
use protocol::{hex_lower, BackupSummary};
use rusqlite::{Connection, OpenFlags};
use serde::ser::{Error as _, SerializeSeq};
use serde::{Serialize, Serializer};
use sha2::{Digest, Sha256};
use tar::{Builder, EntryType, Header};

use crate::restore::archive::{account_extracted_bytes, MAX_RESTORE_EXTRACTED_BYTES};

/// Reserved Hub upload staging prefix; in-flight uploads are not committed backup state.
const UPLOAD_STAGING_PREFIX: &str = ".myrlet-upload-";
const EXCLUDED_FILES: [&str; 3] = ["admin.sock", "hub.lock", "mcp-events.key"];

/// Backup-specific failures with operator-safe messages.
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("the backup output path must be absolute")]
    RelativeOutput,
    #[error("the backup output path already exists")]
    OutputExists,
    #[error("the backup output directory is not available")]
    OutputDirectory,
    #[error("the Hub database snapshot failed")]
    Snapshot,
    #[error("the backup archive could not be written")]
    Archive,
    #[error("the backup exceeds the extracted byte limit for restore")]
    RestoreLimit,
}

impl From<rusqlite::Error> for BackupError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Snapshot
    }
}

impl From<std::io::Error> for BackupError {
    fn from(_: std::io::Error) -> Self {
        Self::Archive
    }
}

/// One file selected for the archive.
struct ArchiveEntry {
    /// Path inside the `.tar.gz` archive, `MyrletHome/hub`-relative with `/` separators.
    archive_path: String,
    source: PathBuf,
}

/// Disk-backed file index so traversing an arbitrarily large Hub tree stays memory-bounded.
struct FileIndex {
    connection: Connection,
    len: usize,
}

impl FileIndex {
    fn create(path: &Path) -> Result<Self, BackupError> {
        let connection = Connection::open(path).map_err(|_| BackupError::Archive)?;
        connection
            .execute_batch(
                "PRAGMA journal_mode = OFF;\
                 PRAGMA synchronous = OFF;\
                 CREATE TABLE entries (\
                     archive_path TEXT PRIMARY KEY,\
                     source BLOB NOT NULL\
                 ) WITHOUT ROWID;\
                 BEGIN IMMEDIATE;",
            )
            .map_err(|_| BackupError::Archive)?;
        Ok(Self { connection, len: 0 })
    }

    fn insert(&mut self, entry: &ArchiveEntry) -> Result<(), BackupError> {
        self.connection
            .execute(
                "INSERT INTO entries (archive_path, source) VALUES (?1, ?2)",
                rusqlite::params![
                    entry.archive_path.as_str(),
                    entry.source.as_os_str().as_bytes()
                ],
            )
            .map_err(|_| BackupError::Archive)?;
        self.len += 1;
        Ok(())
    }

    fn finish(&self) -> Result<(), BackupError> {
        self.connection
            .execute_batch("COMMIT;")
            .map_err(|_| BackupError::Archive)
    }
}

impl ArchiveEntry {
    fn new(archive_path: String, source: PathBuf) -> Self {
        Self {
            archive_path,
            source,
        }
    }
}

/// Write a consistent `.tar.gz` backup of `hub_dir` to `output`.
pub fn create_backup(
    hub_dir: &Path,
    output: &Path,
    now_ms: i64,
) -> Result<BackupSummary, BackupError> {
    create_backup_limited(hub_dir, output, now_ms, MAX_RESTORE_EXTRACTED_BYTES)
}

fn create_backup_limited(
    hub_dir: &Path,
    output: &Path,
    now_ms: i64,
    limit: u64,
) -> Result<BackupSummary, BackupError> {
    if !output.is_absolute() {
        return Err(BackupError::RelativeOutput);
    }
    let parent = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or(BackupError::OutputDirectory)?;
    if !parent.is_dir() {
        return Err(BackupError::OutputDirectory);
    }
    if fs::symlink_metadata(output).is_ok() {
        return Err(BackupError::OutputExists);
    }

    let snapshot_dir = tempfile::Builder::new()
        .prefix("myrlet-backup-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .map_err(|_| BackupError::Snapshot)?;
    let snapshot_path = snapshot_dir.path().join("hub.sqlite");
    // SQLite would otherwise create the destination with a umask-dependent mode.
    protocol::write_private_file_atomic(&snapshot_path, &[]).map_err(|_| BackupError::Snapshot)?;
    snapshot_database(&hub_dir.join("hub.sqlite"), &snapshot_path)?;
    #[cfg(any(test, feature = "test-support"))]
    test_hooks::after_snapshot();

    let mut file_index = FileIndex::create(&snapshot_dir.path().join("file-index.sqlite"))?;
    file_index.insert(&ArchiveEntry::new("hub.sqlite".to_string(), snapshot_path))?;
    let config = hub_dir.join("hub.yaml");
    match fs::symlink_metadata(&config) {
        Ok(_) => file_index.insert(&ArchiveEntry::new("hub.yaml".to_string(), config))?,
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(BackupError::Archive),
    }
    collect_tree(&hub_dir.join("archives"), "archives", &mut file_index)?;
    collect_tree(&hub_dir.join("artifacts"), "artifacts", &mut file_index)?;
    file_index.finish()?;
    let file_count = file_index.len;

    let mut archive = tempfile::Builder::new()
        .prefix(".myrlet-backup-")
        .tempfile_in(parent)
        .map_err(|_| BackupError::OutputDirectory)?;
    let encoded_file_count = {
        let encoder = GzEncoder::new(archive.as_file_mut(), Compression::default());
        let mut builder = Builder::new(encoder);
        let spool = tempfile::Builder::new()
            .prefix("myrlet-manifest-files-")
            .tempfile_in(snapshot_dir.path())
            .map_err(|_| BackupError::Archive)?;
        let mut spool_writer = BufWriter::new(spool.reopen().map_err(|_| BackupError::Archive)?);
        let mut statement = file_index
            .connection
            .prepare("SELECT archive_path, source FROM entries ORDER BY archive_path")
            .map_err(|_| BackupError::Archive)?;
        let mut rows = statement.query([]).map_err(|_| BackupError::Archive)?;
        let mut extracted_bytes = 0;
        while let Some(row) = rows.next().map_err(|_| BackupError::Archive)? {
            let archive_path: String = row.get(0).map_err(|_| BackupError::Archive)?;
            let source: Vec<u8> = row.get(1).map_err(|_| BackupError::Archive)?;
            let entry = ArchiveEntry::new(
                archive_path,
                PathBuf::from(std::ffi::OsString::from_vec(source)),
            );
            let (size_bytes, sha256) = append_file(&mut builder, &entry, now_ms)?;
            account_extracted_bytes(&mut extracted_bytes, size_bytes, limit)
                .map_err(|_| BackupError::RestoreLimit)?;
            let manifest_file = ManifestFile {
                path: entry.archive_path,
                size_bytes,
                sha256,
            };
            serde_json::to_writer(&mut spool_writer, &manifest_file)
                .map_err(|_| BackupError::Archive)?;
            spool_writer
                .write_all(b"\n")
                .map_err(|_| BackupError::Archive)?;
        }
        spool_writer.flush().map_err(|_| BackupError::Archive)?;
        drop(spool_writer);
        drop(rows);
        drop(statement);
        drop(file_index);

        let manifest = StreamedManifest {
            format_version: 1,
            created_at_ms: now_ms,
            hub_version: env!("CARGO_PKG_VERSION"),
            files: ManifestFiles {
                spool: spool.path(),
                len: file_count,
            },
            excluded: EXCLUDED_FILES,
        };
        let mut manifest_file = tempfile::Builder::new()
            .prefix("myrlet-manifest-")
            .tempfile_in(snapshot_dir.path())
            .map_err(|_| BackupError::Archive)?;
        serde_json::to_writer_pretty(manifest_file.as_file_mut(), &manifest)
            .map_err(|_| BackupError::Archive)?;
        manifest_file
            .as_file_mut()
            .flush()
            .map_err(|_| BackupError::Archive)?;
        let manifest_size = manifest_file
            .as_file()
            .metadata()
            .map_err(|_| BackupError::Archive)?
            .len();
        manifest_file
            .as_file_mut()
            .seek(SeekFrom::Start(0))
            .map_err(|_| BackupError::Archive)?;
        account_extracted_bytes(&mut extracted_bytes, manifest_size, limit)
            .map_err(|_| BackupError::RestoreLimit)?;
        let mut header = tar_header(manifest_size, now_ms);
        builder
            .append_data(&mut header, "manifest.json", manifest_file.as_file_mut())
            .map_err(|_| BackupError::Archive)?;
        let count = u32::try_from(file_count).unwrap_or(u32::MAX);
        let encoder = builder.into_inner().map_err(|_| BackupError::Archive)?;
        encoder.finish().map_err(|_| BackupError::Archive)?;
        count
    };
    archive
        .as_file()
        .sync_all()
        .map_err(|_| BackupError::Archive)?;

    let (bytes, sha256) = digest_file(archive.path())?;
    archive.persist_noclobber(output).map_err(|error| {
        if error.error.kind() == std::io::ErrorKind::AlreadyExists {
            BackupError::OutputExists
        } else {
            BackupError::Archive
        }
    })?;
    Ok(BackupSummary {
        output: output.to_string_lossy().into_owned(),
        files: encoded_file_count,
        bytes,
        sha256,
    })
}

#[test]
fn manifest_counts_toward_restore_limit_before_publication() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("hub.sqlite");
    Connection::open(&db)
        .unwrap()
        .execute_batch("CREATE TABLE sample(value)")
        .unwrap();
    let output = root.path().join("backup.tar.gz");
    let limit = db.metadata().unwrap().len();
    assert!(matches!(
        create_backup_limited(root.path(), &output, 0, limit),
        Err(BackupError::RestoreLimit)
    ));
    assert!(!output.exists());
}

/// Copy the live Hub database with the SQLite Online Backup API from a separate read-only
/// connection, so the single writer connection is never held for the copy.
fn snapshot_database(source_path: &Path, snapshot_path: &Path) -> Result<(), BackupError> {
    let source = Connection::open_with_flags(
        source_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    source.busy_timeout(Duration::from_secs(5))?;
    source.execute_batch("PRAGMA query_only = ON;")?;
    let mut destination = Connection::open(snapshot_path)?;
    {
        let backup = rusqlite::backup::Backup::new(&source, &mut destination)?;
        backup.run_to_completion(256, Duration::from_millis(2), None)?;
    }
    Ok(())
}

/// Recursively index regular files under `root`, skipping reserved upload staging names.
fn collect_tree(
    root: &Path,
    archive_prefix: &str,
    index: &mut FileIndex,
) -> Result<(), BackupError> {
    match fs::symlink_metadata(root) {
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(BackupError::Archive),
    }
    let mut stack = vec![(root.to_path_buf(), archive_prefix.to_string())];
    while let Some((directory, prefix)) = stack.pop() {
        protocol::verify_private_dir(&directory).map_err(|_| BackupError::Archive)?;
        for child in fs::read_dir(&directory).map_err(|_| BackupError::Archive)? {
            let child = child.map_err(|_| BackupError::Archive)?;
            let name = child.file_name().to_string_lossy().into_owned();
            let file_type = child.file_type()?;
            if file_type.is_symlink() {
                return Err(BackupError::Archive);
            }
            if file_type.is_file() && name.starts_with(UPLOAD_STAGING_PREFIX) {
                continue;
            }
            let path = child.path();
            let archive_path = format!("{prefix}/{name}");
            if file_type.is_dir() {
                stack.push((path, archive_path));
            } else if file_type.is_file() {
                index.insert(&ArchiveEntry::new(archive_path, path))?;
            }
        }
    }
    Ok(())
}

/// Append one file to the tar stream and return its archived size and SHA-256.
fn append_file(
    builder: &mut Builder<GzEncoder<&mut File>>,
    entry: &ArchiveEntry,
    now_ms: i64,
) -> Result<(u64, String), BackupError> {
    let file = protocol::open_private_read(&entry.source).map_err(|_| BackupError::Archive)?;
    let size = file.metadata().map_err(|_| BackupError::Archive)?.len();
    let mut reader = HashingReader::new(file);
    let mut header = tar_header(size, now_ms);
    builder
        .append_data(&mut header, &entry.archive_path, &mut reader)
        .map_err(|_| BackupError::Archive)?;
    if reader.bytes != size {
        return Err(BackupError::Archive);
    }
    Ok((size, reader.sha256()))
}

fn tar_header(size: u64, now_ms: i64) -> Header {
    let mut header = Header::new_gnu();
    header.set_entry_type(EntryType::Regular);
    header.set_size(size);
    header.set_mode(0o600);
    header.set_mtime(now_ms.max(0) as u64 / 1000);
    header
}

struct HashingReader<R> {
    inner: R,
    hasher: Sha256,
    bytes: u64,
}

impl<R: Read> HashingReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
            bytes: 0,
        }
    }

    fn sha256(self) -> String {
        hex_lower(self.hasher.finalize())
    }
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.hasher.update(&buffer[..read]);
        self.bytes += read as u64;
        Ok(read)
    }
}

fn digest_file(path: &Path) -> Result<(u64, String), BackupError> {
    let mut file = File::open(path).map_err(|_| BackupError::Archive)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut bytes = 0u64;
    loop {
        let read = file.read(&mut buffer).map_err(|_| BackupError::Archive)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        bytes += read as u64;
    }
    Ok((bytes, hex_lower(hasher.finalize())))
}

/// Manifest shape that streams per-file metadata from the private spool.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StreamedManifest<'a> {
    format_version: u32,
    created_at_ms: i64,
    hub_version: &'a str,
    files: ManifestFiles<'a>,
    excluded: [&'a str; 3],
}

struct ManifestFiles<'a> {
    spool: &'a Path,
    len: usize,
}

impl Serialize for ManifestFiles<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut sequence = serializer.serialize_seq(Some(self.len))?;
        let file = File::open(self.spool).map_err(S::Error::custom)?;
        let mut reader = BufReader::new(file);
        let mut line = String::new();
        for _ in 0..self.len {
            line.clear();
            if reader.read_line(&mut line).map_err(S::Error::custom)? == 0 {
                return Err(S::Error::custom("manifest file spool ended early"));
            }
            let file: ManifestFile = serde_json::from_str(&line).map_err(S::Error::custom)?;
            sequence.serialize_element(&file)?;
        }
        sequence.end()
    }
}

/// Manifest listing every archived file other than the manifest itself.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Manifest {
    pub(crate) format_version: u32,
    pub(crate) created_at_ms: i64,
    pub(crate) hub_version: String,
    pub(crate) files: Vec<ManifestFile>,
    pub(crate) excluded: Vec<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ManifestFile {
    pub(crate) path: String,
    pub(crate) size_bytes: u64,
    pub(crate) sha256: String,
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_hooks {
    use std::sync::{Arc, Mutex, PoisonError};

    pub type Hook = Arc<dyn Fn() + Send + Sync>;

    static AFTER_SNAPSHOT: Mutex<Option<Hook>> = Mutex::new(None);

    /// Install a one-shot hook run after the SQLite snapshot and before Archive/Artifact capture.
    pub fn set_after_snapshot_hook(hook: Hook) {
        *AFTER_SNAPSHOT
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(hook);
    }

    pub(super) fn after_snapshot() {
        let hook = AFTER_SNAPSHOT
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(hook) = hook {
            hook();
        }
    }
}
