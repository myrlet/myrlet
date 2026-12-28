//! `MYRLET_HOME` canonical layout (`storage.md`) and the fail-closed path,
//! symlink, and permission rules of `authorization.md`.

use crate::id::TaskId;
use std::fs::{self, Metadata};
use std::io::{ErrorKind, Write};
use std::path::{Component, Path, PathBuf};

/// Unlink a leftover socket after the instance lock is held; a non-socket entry is refused.
#[cfg(unix)]
pub fn remove_stale_socket(path: &Path) -> Result<(), std::io::Error> {
    use std::os::unix::fs::FileTypeExt;
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_socket() => std::fs::remove_file(path),
        Ok(_) => Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("{path:?} exists and is not a socket; refusing to replace it"),
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

const ENV_MYRLET_HOME: &str = "MYRLET_HOME";

/// Declares `root`-relative accessors so the layout has exactly one definition.
macro_rules! layout {
    ($($(#[$meta:meta])* $name:ident => $($segment:literal).+;)*) => {$(
        $(#[$meta])*
        pub fn $name(&self) -> PathBuf {
            self.root$(.join($segment))+
        }
    )*};
}

/// Failure to resolve or safely use a Myrlet-managed path.
#[derive(Debug, thiserror::Error)]
pub enum PathError {
    #[error("MYRLET_HOME is empty or unset")]
    Empty,
    #[error("path must be absolute")]
    RelativePath,
    #[error("path must not contain parent-directory (`..`) components")]
    ParentTraversal,
    #[error("path must not be inside a Git repository")]
    InsideGitRepo,
    #[error("managed path {path:?} must not be a symlink")]
    Symlink { path: PathBuf },
    #[error("managed path {path:?} must be a directory")]
    NotDirectory { path: PathBuf },
    #[error("managed path {path:?} must be a regular file")]
    NotRegularFile { path: PathBuf },
    #[error("managed path {path:?} is accessible by group or others (mode {mode:o})")]
    PermissiveMode { path: PathBuf, mode: u32 },
    #[error("managed path {path:?} is not owned by the current effective user")]
    NotOwned { path: PathBuf },
    #[error("I/O error at {path:?}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// Resolved `MYRLET_HOME` root with the canonical child paths.
#[derive(Debug, Clone)]
pub struct MyrletHome {
    root: PathBuf,
}

impl MyrletHome {
    /// The resolved `MYRLET_HOME` root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Resolve from an explicit override, else `MYRLET_HOME`. The root must be
    /// absolute, free of `..`, outside a Git checkout, unsymlinked, and a directory.
    pub fn resolve(override_root: Option<&Path>) -> Result<Self, PathError> {
        let root = match override_root {
            Some(path) => path.to_path_buf(),
            None => match std::env::var_os(ENV_MYRLET_HOME) {
                Some(value) if !value.is_empty() => PathBuf::from(value),
                _ => return Err(PathError::Empty),
            },
        };
        if root.as_os_str().is_empty() {
            return Err(PathError::Empty);
        }
        if !root.is_absolute() {
            return Err(PathError::RelativePath);
        }
        if root.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(PathError::ParentTraversal);
        }

        // Symlink/non-directory checks come first: a bad root must never be
        // masked by (or reported as) the Git-repository check. Mode and ownership are
        // enforced on managed children, never on the operator-supplied root, which may be
        // shared or sticky and is never chmod-ed.
        match fs::symlink_metadata(&root) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(PathError::Symlink { path: root })
            }
            Ok(metadata) if !metadata.is_dir() => {
                return Err(PathError::NotDirectory { path: root })
            }
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(source) => return Err(io_error(&root, source)),
        }
        if is_inside_git_repo(&root)? {
            return Err(PathError::InsideGitRepo);
        }
        Ok(Self { root })
    }

    layout! {
        /// `credentials.json` (mode `0600`): the operator CLI's Admin credential.
        admin_credentials => "credentials.json";
        /// `hub/hub.yaml`.
        hub_config => "hub"."hub.yaml";
        /// `hub/hub.sqlite` (mode `0600`).
        hub_database => "hub"."hub.sqlite";
        /// `hub/hub.lock` (mode `0600`).
        hub_lock => "hub"."hub.lock";
        /// `hub/admin.sock` (mode `0600`): the Hub-local Root control socket.
        hub_admin_socket => "hub"."admin.sock";
        /// `hub/artifacts/` (mode `0700`): one directory per Task holding confirmed Artifacts.
        hub_artifacts_dir => "hub"."artifacts";
        /// `hub/archives/` (mode `0700`): one verified compressed archive file per Task.
        hub_archives_dir => "hub"."archives";
        /// `worker/`.
        worker_dir => "worker";
        /// `worker/worker.yaml`.
        worker_config => "worker"."worker.yaml";
        /// `worker/credentials.json` (mode `0600`).
        worker_credentials => "worker"."credentials.json";
        /// `worker/worker.lock` (mode `0600`).
        worker_lock => "worker"."worker.lock";
        /// `worker/tasks/` (mode `0700`): one directory per Task.
        worker_tasks_dir => "worker"."tasks";
        /// `worker/control.sock` (owner-only local CLI channel).
        worker_control_socket => "worker"."control.sock";
    }

    /// `worker/tasks/<taskId>/` (`0700`); the validated Task ID is one safe segment.
    pub fn worker_task_dir(&self, task_id: &TaskId) -> PathBuf {
        self.worker_tasks_dir().join(task_id.as_str())
    }
}

/// Create the operator-supplied root directory (`0700`) and any missing parents if absent.
///
/// Existing ancestors and the root itself are accepted as directories without changing their
/// owner or mode; a symlink or non-directory at the root fails closed.
pub fn ensure_root_dir(path: &Path) -> Result<(), PathError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(PathError::Symlink {
                path: path.to_path_buf(),
            })
        }
        Ok(metadata) if !metadata.is_dir() => {
            return Err(PathError::NotDirectory {
                path: path.to_path_buf(),
            })
        }
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(source) => return Err(io_error(path, source)),
    }

    let mut missing = vec![path.to_path_buf()];
    let mut ancestor = path.parent();
    while let Some(dir) = ancestor {
        match fs::metadata(dir) {
            Ok(metadata) if metadata.is_dir() => break,
            Ok(_) => {
                return Err(PathError::NotDirectory {
                    path: dir.to_path_buf(),
                })
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                missing.push(dir.to_path_buf());
                ancestor = dir.parent();
            }
            Err(source) => return Err(io_error(dir, source)),
        }
    }
    for dir in missing.iter().rev() {
        match create_private_dir(dir) {
            Ok(()) => {}
            Err(PathError::Io { source, .. }) if source.kind() == ErrorKind::AlreadyExists => {
                let metadata = fs::symlink_metadata(dir).map_err(|source| io_error(dir, source))?;
                if metadata.file_type().is_symlink() {
                    return Err(PathError::Symlink { path: dir.clone() });
                }
                if !metadata.is_dir() {
                    return Err(PathError::NotDirectory { path: dir.clone() });
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Create a `0700` dir if absent, else verify it; symlinked, non-dir, or group/world-
/// accessible dirs fail closed and are never `chmod`-ed. Always re-verifies.
pub fn ensure_private_dir(path: &Path) -> Result<(), PathError> {
    // Create unconditionally rather than check-then-create: a concurrent creator (another
    // Worker path or a test) can win the race between any pre-check and the `create` call.
    // An existing entry is then verified below, which still fails closed on a symlink,
    // a non-directory, or a widened mode.
    match create_private_dir(path) {
        Ok(()) => {}
        Err(PathError::Io { source, .. }) if source.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    verify_private_dir(path)
}

/// Verify an existing directory is a non-symlink, owner-only (`0700`) directory.
///
/// Unlike [`ensure_private_dir`] this never creates anything: a missing path is an error,
/// and a symlinked, non-directory, or group/world-accessible directory fails closed
/// unmodified. Used to vet directory entries before recovery reads or writes.
pub fn verify_private_dir(path: &Path) -> Result<(), PathError> {
    verify_entry(path, true)
}

/// Verify an existing file is private (`0600`-equivalent); missing files pass, while
/// symlinks, non-files, and permissive modes fail closed unmodified.
pub fn verify_private_file(path: &Path) -> Result<(), PathError> {
    if is_missing(path) {
        return Ok(());
    }
    verify_entry(path, false)
}

/// Atomically write `bytes` to a `0600` file in a private parent: `verify_private_file`
/// vets the destination (symlink/mode) first, then a synced `0600` sibling is renamed in
/// and the parent directory entry is synced, so the write survives a crash or power loss.
pub fn write_private_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), PathError> {
    let parent = path.parent().ok_or_else(|| PathError::NotDirectory {
        path: path.to_path_buf(),
    })?;
    ensure_private_dir(parent)?;
    verify_private_file(path)?; // existing destinations must already be symlink-free & private

    let (temp_path, mut file) = create_temp_sibling(path)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(source) = written {
        let _ = fs::remove_file(&temp_path);
        return Err(io_error(&temp_path, source));
    }
    if let Err(source) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(io_error(path, source));
    }
    sync_dir_entries(parent)?;
    Ok(())
}

/// Read a root-level credential file whose parent is the operator-supplied `MYRLET_HOME`.
///
/// The root itself may be shared or sticky and is never chmod-ed, so only the file is
/// vetted: an absent file is `NotFound`, and a symlink, non-file, foreign owner, or
/// group/world-accessible mode fails closed. The descriptor is re-checked after opening so
/// a swapped path cannot widen what this returns.
pub fn open_root_private_read(path: &Path) -> Result<fs::File, PathError> {
    verify_private_file(path)?;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|source| io_error(path, source))?;
    verify_private_file_handle(path, &file)?;
    Ok(file)
}

/// Atomically write a root-level `0600` file whose parent is the shared `MYRLET_HOME`.
///
/// Unlike [`write_private_file_atomic`] the parent is only checked for existence and
/// non-symlink status, never its owner or mode, because the operator owns the root. The
/// written file itself is still created `0600` and the rename is synced.
pub fn write_root_private_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), PathError> {
    let parent = path.parent().ok_or_else(|| PathError::NotDirectory {
        path: path.to_path_buf(),
    })?;
    match fs::symlink_metadata(parent) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(PathError::Symlink {
                path: parent.to_path_buf(),
            })
        }
        Ok(metadata) if !metadata.is_dir() => {
            return Err(PathError::NotDirectory {
                path: parent.to_path_buf(),
            })
        }
        Ok(_) => {}
        Err(source) => return Err(io_error(parent, source)),
    }
    verify_private_file(path)?;

    let (temp_path, mut file) = create_temp_sibling(path)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(source) = written {
        let _ = fs::remove_file(&temp_path);
        return Err(io_error(&temp_path, source));
    }
    if let Err(source) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(io_error(path, source));
    }
    sync_dir_entries(parent)
}

/// Read credentials only from a private parent and a verified file descriptor.
pub fn open_private_read(path: &Path) -> Result<fs::File, PathError> {
    let parent = path.parent().ok_or_else(|| PathError::NotDirectory {
        path: path.to_path_buf(),
    })?;
    verify_private_dir(parent)?;
    verify_private_file(path)?;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|source| io_error(path, source))?;
    verify_private_file_handle(path, &file)?;
    Ok(file)
}

/// Check the descriptor used for I/O, including changes between path lookup and open.
pub fn verify_private_file_handle(path: &Path, file: &fs::File) -> Result<(), PathError> {
    let metadata = file.metadata().map_err(|source| io_error(path, source))?;
    if !metadata.is_file() {
        return Err(PathError::NotRegularFile {
            path: path.to_path_buf(),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no arguments or preconditions.
        if metadata.uid() != unsafe { libc::geteuid() } {
            return Err(PathError::NotOwned {
                path: path.to_path_buf(),
            });
        }
    }
    verify_owner_only(path, &metadata)
}

/// Verify the SQLite database file and any existing `-wal` / `-shm` sidecars.
pub fn verify_sqlite_sidecars(db_path: &Path) -> Result<(), PathError> {
    for suffix in ["", "-wal", "-shm"] {
        let mut sidecar = db_path.as_os_str().to_owned();
        sidecar.push(suffix);
        verify_private_file(Path::new(&sidecar))?;
    }
    Ok(())
}

fn io_error(path: &Path, source: std::io::Error) -> PathError {
    PathError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// `true` only for an absent path; broken links still count as present.
fn is_missing(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(error) if error.kind() == ErrorKind::NotFound)
}

/// Re-read `path` and require a non-symlink, owner-only directory (or regular file).
fn verify_entry(path: &Path, want_dir: bool) -> Result<(), PathError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| io_error(path, source))?;
    if metadata.file_type().is_symlink() {
        return Err(PathError::Symlink {
            path: path.to_path_buf(),
        });
    }
    if metadata.is_dir() != want_dir || (!want_dir && !metadata.is_file()) {
        return Err(if want_dir {
            PathError::NotDirectory {
                path: path.to_path_buf(),
            }
        } else {
            PathError::NotRegularFile {
                path: path.to_path_buf(),
            }
        });
    }
    verify_owner_only(path, &metadata)
}

fn verify_owner_only(path: &Path, metadata: &Metadata) -> Result<(), PathError> {
    use std::os::unix::fs::PermissionsExt;
    let mode = metadata.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(PathError::PermissiveMode {
            path: path.to_path_buf(),
            mode,
        });
    }
    Ok(())
}

/// Create a `0700` dir (never recursive: parents are verified separately) and sync the
/// parent directory entry so the new directory survives a crash or power loss.
fn create_private_dir(path: &Path) -> Result<(), PathError> {
    use std::os::unix::fs::DirBuilderExt;
    let created = fs::DirBuilder::new().mode(0o700).create(path);
    created.map_err(|source| io_error(path, source))?;
    // A filesystem root has no parent and can never be created, so this only runs for a
    // real child; an empty parent (bare relative name) resolves to the current directory.
    if let Some(parent) = path.parent() {
        sync_dir_entries(parent)?;
    }
    Ok(())
}

/// Flush a directory's own entries (a new child or a rename) to stable storage.
///
/// Syncing a file persists its contents but not its name in the parent directory, so a
/// `rename` is only durable after the parent is synced too. Linux accepts `fsync` on a
/// directory descriptor, and Darwin accepts it on local APFS/HFS+ (the contract requires
/// `MYRLET_HOME` to be on a local filesystem). An unsupported filesystem therefore fails
/// closed instead of silently reporting a durable write.
fn sync_dir_entries(dir: &Path) -> Result<(), PathError> {
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    let handle = fs::File::open(dir).map_err(|source| io_error(dir, source))?;
    handle.sync_all().map_err(|source| io_error(dir, source))
}

/// Create a unique hidden sibling temp file with `0600`: `create_new` never adopts a
/// pre-existing file's wider mode, and the sibling keeps the `rename` atomic.
fn create_temp_sibling(path: &Path) -> Result<(PathBuf, fs::File), PathError> {
    let parent = path.parent().ok_or_else(|| PathError::NotDirectory {
        path: path.to_path_buf(),
    })?;
    let name = path.file_name().ok_or_else(|| PathError::NotRegularFile {
        path: path.to_path_buf(),
    })?;
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;
    for attempt in 0..5 {
        let temp = parent.join(format!(
            ".{}.tmp.{attempt}.{:016x}",
            name.to_string_lossy(),
            rand::random::<u64>()
        ));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        match options.open(&temp) {
            Ok(file) => return Ok((temp, file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(source) => return Err(io_error(&temp, source)),
        }
    }
    Err(io_error(
        path,
        std::io::Error::new(ErrorKind::AlreadyExists, "temp name collision"),
    ))
}

/// Walk ancestors for `.git` via `symlink_metadata`: dangling links still mark a checkout,
/// while only a genuinely absent entry means "not a checkout". Any other error, including
/// `EACCES`, fails closed instead of silently allowing the root.
fn is_inside_git_repo(path: &Path) -> Result<bool, PathError> {
    for dir in path.ancestors() {
        let marker = dir.join(".git");
        match fs::symlink_metadata(&marker) {
            Ok(_) => return Ok(true),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(source) => return Err(io_error(&marker, source)),
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn sync_dir_entries_handles_local_directories_and_relative_parents() {
        let dir = tempfile::tempdir().expect("tempdir");
        sync_dir_entries(dir.path()).expect("an existing local directory syncs");
        let missing = dir.path().join("missing");
        assert!(matches!(
            sync_dir_entries(&missing),
            Err(PathError::Io { .. })
        ));
        // `Path::parent` of a bare relative name is empty; it means the current directory.
        sync_dir_entries(Path::new("")).expect("an empty directory path means `.`");
    }

    #[test]
    #[cfg(unix)]
    fn creating_and_atomically_filling_a_task_directory_persists_the_file() {
        let root = tempfile::tempdir().expect("tempdir");
        let worker = root.path().join("worker");
        let tasks = worker.join("tasks");
        create_private_dir(&worker).expect("worker dir");
        create_private_dir(&tasks).expect("tasks dir");
        let task = tasks.join("task_01-sync");
        let record = task.join("task.json");

        // The leaf Task directory is created by the write path itself, as on a claim.
        write_private_file_atomic(&record, b"{}").expect("atomic write creates the task dir");
        assert_eq!(fs::read(&record).expect("read back"), b"{}");
        assert_eq!(
            fs::read_dir(&task)
                .expect("read_dir")
                .map(|entry| entry.expect("entry").file_name())
                .collect::<Vec<_>>(),
            vec![std::ffi::OsString::from("task.json")],
            "no temp sibling remains after the synced rename"
        );
    }

    #[test]
    #[cfg(unix)]
    fn git_check_fails_closed_on_permission_errors() {
        use std::os::unix::fs::PermissionsExt;

        // Root can traverse a `000` directory, so the probe cannot produce `EACCES` there.
        // SAFETY: `geteuid` takes no arguments and only reads the current process credential.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let blocked = dir.path().join("blocked");
        fs::create_dir(&blocked).expect("blocked dir");
        fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000)).expect("chmod");
        let probe = blocked.join("child");
        let result = is_inside_git_repo(&probe);
        fs::set_permissions(&blocked, fs::Permissions::from_mode(0o700)).expect("restore");
        assert!(matches!(
            result,
            Err(PathError::Io { source, .. })
                if source.kind() == ErrorKind::PermissionDenied
        ));
    }
}

#[cfg(all(test, unix))]
#[test]
fn only_an_actual_socket_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("file");
    let socket = dir.path().join("socket");
    fs::write(&file, b"keep").unwrap();
    assert!(remove_stale_socket(&file).is_err());
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&socket, &link).unwrap();
    assert!(remove_stale_socket(&link).is_err());
    assert!(link.is_symlink());
    drop(listener);
    remove_stale_socket(&socket).unwrap();
    assert!(!socket.exists());
    assert_eq!(fs::read(file).unwrap(), b"keep");
}

#[cfg(all(test, unix))]
#[test]
fn atomic_write_does_not_follow_a_symlink() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let target = dir.path().join("target");
    let link = dir.path().join("link");
    fs::write(&target, b"secret").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let error = write_private_file_atomic(&link, b"nope").unwrap_err();
    assert!(matches!(error, PathError::Symlink { .. }), "{error:?}");
    assert_eq!(fs::read(&target).unwrap(), b"secret");
}
