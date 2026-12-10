//! Bounded, read-only location of one native Harness Session file.
//!
//! Myrlet never manages Session persistence: the operator installs and stores the Harness
//! however they choose and names that Session root in `worker.yaml`. This module resolves
//! exactly the file the Task's own native Session ID names, verifies the Worker can open it
//! for reading, and stops there — it never reads a record, never writes, renames, or deletes
//! a native file, and never falls back to modification time or an unrelated Session.
//!
//! **Attribution scope.** The native Session ID is the only owner signal. For Pi and Claude
//! Code the Harness writes under the directory it derives from the Task's own working
//! directory, so that directory is an *authoritative boundary*: nothing outside it is
//! considered, and no whole-root fallback is attempted. Codex has no cwd component; its
//! authoritative scope is the root's numeric `YYYY/MM/DD` partitions.
//!
//! **Traversal safety (Unix).** The operator-supplied root is the trust boundary: it is
//! opened once (after canonicalizing it), and every descendant
//! directory and the final file are opened relative to an open directory descriptor with
//! no-follow semantics (`openat` + `O_NOFOLLOW`). A path is never reopened by name to escape
//! the root during a rename or symlink race. A returned [`ResolvedSession::path`] is a
//! point-in-time observation for display; it is not a handle that guarantees a later open of
//! that name reaches the same file.
//!
//! **Completeness.** A search that stops early (entry budget) or cannot enumerate a directory
//! (permission or I/O error) is *incomplete*. An incomplete search never reports success on
//! an unproven unique candidate, and never reports a plain "not found"; it returns
//! [`ResolveError::Incomplete`]. Proven ambiguity always wins.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use crate::harness::{HarnessKind, Layout};

/// A Session file located under the configured root and confirmed openable for reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSession {
    pub session_id: String,
    /// A point-in-time observation. See the module docs.
    pub path: PathBuf,
}

/// Why a Session could not be resolved. Each case is explicit; none affects Task execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolveError {
    /// The Harness emitted no native Session ID for this Task.
    NoSessionId,
    /// The observed Session ID is not a safe filename token.
    UnsafeSessionId,
    /// The configured root is missing or is not a directory.
    RootUnavailable,
    /// No file under the authoritative scope carries this Session ID, and the search
    /// completed.
    NotFound,
    /// More than one file matched within the authoritative scope, so Myrlet refuses to choose.
    Ambiguous,
    /// The search could not complete (entry budget or an unreadable directory), so uniqueness
    /// could not be proven.
    Incomplete,
    /// The Session resolved but could not be opened for reading.
    NotReadable(SessionIoError),
}

/// A bounded, path-free reason a resolved Session file could not be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionIoError {
    /// The Worker's OS user lacks permission.
    PermissionDenied,
    /// The entry is a symlink, directory, or other non-regular file.
    NotARegularFile,
    /// Any other I/O failure while opening.
    Other,
}

/// Total directory entries one resolution may examine. Hitting it makes the search
/// [`ResolveError::Incomplete`] rather than scanning without a bound.
const MAX_ENTRIES: usize = 20_000;

/// Resolve the Session file for `session_id` under `session_dir`.
///
/// `task_dir` is this Task's private working directory, which Pi and Claude Code encode into
/// the Session path. Resolution is bounded and read-only.
pub fn resolve(
    kind: HarnessKind,
    session_dir: &Path,
    session_id: Option<&str>,
    task_dir: &Path,
) -> Result<ResolvedSession, ResolveError> {
    let Some(session_id) = session_id else {
        return Err(ResolveError::NoSessionId);
    };
    if !safe_session_id(session_id) {
        return Err(ResolveError::UnsafeSessionId);
    }
    let root = Dir::open_root(session_dir).map_err(|_| ResolveError::RootUnavailable)?;
    let mut search = Search {
        layout: kind.harness().sessions.layout,
        session_id,
        budget: MAX_ENTRIES,
        incomplete: false,
        found: Vec::new(),
    };

    match search.layout {
        Layout::Pi | Layout::Claude => {
            if let Some(directory) = cwd_directory(search.layout, task_dir) {
                match root.open_child(OsStr::new(&directory)) {
                    Ok(Some(dir)) => search.scan_dir(&dir),
                    // A missing or non-directory cwd path is a complete negative: the
                    // Harness only writes Sessions under its own working directory.
                    Ok(None) => {}
                    Err(()) => search.incomplete = true,
                }
            } else {
                // A Task directory that cannot be encoded cannot name a Session.
                search.incomplete = true;
            }
        }
        Layout::Codex => search.scan_codex(&root),
    }
    search.finish(session_id)
}

/// Whether `value` is a safe native Session ID token. It is never used to build a path
/// directly; matching is by file name, and this check rejects anything a Harness could not
/// legitimately produce.
fn safe_session_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// The Harness's cwd-encoded subdirectory, for the layouts that have one.
fn cwd_directory(layout: Layout, task_dir: &Path) -> Option<String> {
    let resolved = task_dir
        .canonicalize()
        .unwrap_or_else(|_| task_dir.to_path_buf());
    let text = resolved.to_str()?;
    Some(match layout {
        Layout::Pi => format!("--{}--", text.trim_start_matches('/').replace('/', "-")),
        // Claude Code also folds `_` into the separator alongside `/`, `.` and a space.
        Layout::Claude => text.replace(['/', '.', '_', ' '], "-"),
        Layout::Codex => return None,
    })
}

/// Strict filename match for one Harness layout. Anything else in the directory is an
/// unrelated file, including a backup or copy that merely contains the ID.
fn name_matches(layout: Layout, name: &str, session_id: &str) -> bool {
    match layout {
        // Pi: `<YYYY-MM-DDTHH-MM-SS-mmmZ>_<sessionId>.jsonl`.
        Layout::Pi => name
            .strip_suffix(&format!("_{session_id}.jsonl"))
            .is_some_and(is_pi_timestamp),
        // Claude Code: `<sessionId>.jsonl`.
        Layout::Claude => name == format!("{session_id}.jsonl"),
        // Codex: `rollout-<YYYY-MM-DDTHH-MM-SS>-<sessionId>.jsonl`.
        Layout::Codex => name
            .strip_prefix("rollout-")
            .and_then(|rest| rest.strip_suffix(&format!("-{session_id}.jsonl")))
            .is_some_and(is_codex_timestamp),
    }
}

/// `YYYY-MM-DDTHH-MM-SS-mmmZ` (24 bytes), the timestamp Pi prefixes a Session name with.
fn is_pi_timestamp(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 24
        && digits(&bytes[0..4])
        && bytes[4] == b'-'
        && digits(&bytes[5..7])
        && bytes[7] == b'-'
        && digits(&bytes[8..10])
        && bytes[10] == b'T'
        && digits(&bytes[11..13])
        && bytes[13] == b'-'
        && digits(&bytes[14..16])
        && bytes[16] == b'-'
        && digits(&bytes[17..19])
        && bytes[19] == b'-'
        && digits(&bytes[20..23])
        && bytes[23] == b'Z'
}

/// `YYYY-MM-DDTHH-MM-SS` (19 bytes), the timestamp Codex puts in a rollout name.
fn is_codex_timestamp(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 19
        && digits(&bytes[0..4])
        && bytes[4] == b'-'
        && digits(&bytes[5..7])
        && bytes[7] == b'-'
        && digits(&bytes[8..10])
        && bytes[10] == b'T'
        && digits(&bytes[11..13])
        && bytes[13] == b'-'
        && digits(&bytes[14..16])
        && bytes[16] == b'-'
        && digits(&bytes[17..19])
}

fn digits(bytes: &[u8]) -> bool {
    bytes.iter().all(u8::is_ascii_digit)
}

/// A Codex `YYYY`/`MM`/`DD` directory component.
fn is_date_component(name: &str, length: usize) -> bool {
    name.len() == length && digits(name.as_bytes())
}

/// One entry the search saw in a directory.
struct Entry {
    name: String,
    is_file: bool,
    is_dir: bool,
}

/// One matching file and whether it can be opened.
struct Candidate {
    path: PathBuf,
    open: Result<(), SessionIoError>,
}

/// One bounded resolution's search state.
struct Search<'a> {
    layout: Layout,
    session_id: &'a str,
    budget: usize,
    /// The search stopped before it could enumerate everything in scope.
    incomplete: bool,
    found: Vec<Candidate>,
}

impl Search<'_> {
    /// Consume one entry of budget; `false` means the search is now incomplete.
    fn take(&mut self) -> bool {
        if self.budget == 0 {
            self.incomplete = true;
            return false;
        }
        self.budget -= 1;
        true
    }

    /// Whether the search can stop: two matches already prove ambiguity.
    fn done(&self) -> bool {
        self.found.len() > 1
    }

    /// Scan one directory for a strictly matching regular file.
    fn scan_dir(&mut self, dir: &Dir) {
        let entries = match dir.entries() {
            Ok(entries) => entries,
            Err(()) => {
                self.incomplete = true;
                return;
            }
        };
        for entry in entries {
            if self.done() || !self.take() {
                return;
            }
            if !entry.is_file || !name_matches(self.layout, &entry.name, self.session_id) {
                continue;
            }
            let open = dir.open_file(OsStr::new(&entry.name));
            self.found.push(Candidate {
                path: dir.path.join(&entry.name),
                open,
            });
        }
    }

    /// Codex: descend the numeric date partitions, newest first, and scan each day.
    fn scan_codex(&mut self, root: &Dir) {
        for year in self.dated_children(root, 4) {
            for month in self.dated_children(&year, 2) {
                for day in self.dated_children(&month, 2) {
                    self.scan_dir(&day);
                    if self.done() || self.incomplete {
                        return;
                    }
                }
            }
        }
    }

    /// Numeric `YYYY`/`MM`/`DD` child directories, newest first.
    fn dated_children(&mut self, dir: &Dir, length: usize) -> Vec<Dir> {
        let entries = match dir.entries() {
            Ok(entries) => entries,
            Err(()) => {
                self.incomplete = true;
                return Vec::new();
            }
        };
        let mut names: Vec<String> = Vec::new();
        for entry in entries {
            if !self.take() {
                return Vec::new();
            }
            if entry.is_dir && is_date_component(&entry.name, length) {
                names.push(entry.name);
            }
        }
        names.sort_by(|a, b| b.cmp(a));
        let mut dirs = Vec::new();
        for name in names {
            match dir.open_child(OsStr::new(&name)) {
                Ok(Some(child)) => dirs.push(child),
                // Vanished between listing and opening: not searched, but not an error.
                Ok(None) => {}
                Err(()) => {
                    self.incomplete = true;
                    return dirs;
                }
            }
        }
        dirs
    }

    fn finish(self, session_id: &str) -> Result<ResolvedSession, ResolveError> {
        match self.found.len() {
            0 if self.incomplete => Err(ResolveError::Incomplete),
            0 => Err(ResolveError::NotFound),
            1 => {
                let candidate = self.found.into_iter().next().expect("one candidate");
                if let Err(error) = candidate.open {
                    return Err(ResolveError::NotReadable(error));
                }
                if self.incomplete {
                    // A further matching file could exist in the unexamined remainder.
                    return Err(ResolveError::Incomplete);
                }
                Ok(ResolvedSession {
                    session_id: session_id.to_owned(),
                    path: candidate.path,
                })
            }
            // Proven ambiguity is reported even if the search was also incomplete.
            _ => Err(ResolveError::Ambiguous),
        }
    }
}

/// One opened directory. On Unix it is a real descriptor; on other targets the path is
/// best-effort without the descriptor guarantees.
struct Dir {
    /// Point-in-time display path, used only to report a candidate.
    path: PathBuf,
    #[cfg(unix)]
    fd: std::os::fd::OwnedFd,
}

impl Dir {
    #[cfg(unix)]
    fn open_root(path: &Path) -> io::Result<Self> {
        use rustix::fs::{open, Mode, OFlags};
        let canonical = path.canonicalize()?;
        let fd = open(
            &canonical,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(errno_to_io)?;
        Ok(Self {
            path: canonical,
            fd,
        })
    }

    #[cfg(unix)]
    fn open_child(&self, name: &OsStr) -> Result<Option<Self>, ()> {
        use rustix::fs::{openat, Mode, OFlags};
        use rustix::io::Errno;
        match openat(
            &self.fd,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => Ok(Some(Self {
                path: self.path.join(name),
                fd,
            })),
            // Missing, not a directory, or a symlink: never followed, so not a candidate.
            Err(Errno::NOENT) | Err(Errno::NOTDIR) | Err(Errno::LOOP) => Ok(None),
            Err(_) => Err(()),
        }
    }

    #[cfg(unix)]
    fn entries(&self) -> Result<Vec<Entry>, ()> {
        use rustix::fs::Dir as RustixDir;
        let mut dir = RustixDir::read_from(&self.fd).map_err(|_| ())?;
        let mut entries = Vec::new();
        while let Some(entry) = dir.read() {
            let entry = entry.map_err(|_| ())?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let file_type = entry.file_type();
            entries.push(Entry {
                name,
                is_file: file_type.is_file(),
                is_dir: file_type.is_dir(),
            });
        }
        Ok(entries)
    }

    #[cfg(unix)]
    fn open_file(&self, name: &OsStr) -> Result<(), SessionIoError> {
        use rustix::fs::{openat, Mode, OFlags};
        let file = openat(
            &self.fd,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|error| SessionIoError::from_raw_os_error(error.raw_os_error()))?;
        let file = File::from(file);
        if !file
            .metadata()
            .map_err(|_| SessionIoError::Other)?
            .is_file()
        {
            return Err(SessionIoError::NotARegularFile);
        }
        Ok(())
    }

    #[cfg(not(unix))]
    fn open_root(path: &Path) -> io::Result<Self> {
        let canonical = path.canonicalize()?;
        if !std::fs::metadata(&canonical)?.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        Ok(Self { path: canonical })
    }

    #[cfg(not(unix))]
    fn open_child(&self, name: &OsStr) -> Result<Option<Self>, ()> {
        let path = self.path.join(name);
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_dir() => Ok(Some(Self { path })),
            // Missing, not a directory, or a symlink: never followed.
            Ok(_) => Ok(None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(()),
        }
    }

    #[cfg(not(unix))]
    fn entries(&self) -> Result<Vec<Entry>, ()> {
        let read_dir = std::fs::read_dir(&self.path).map_err(|_| ())?;
        let mut entries = Vec::new();
        for entry in read_dir {
            let entry = entry.map_err(|_| ())?;
            let file_type = entry.file_type().map_err(|_| ())?;
            entries.push(Entry {
                name: entry.file_name().to_string_lossy().into_owned(),
                is_file: file_type.is_file(),
                is_dir: file_type.is_dir(),
            });
        }
        Ok(entries)
    }

    #[cfg(not(unix))]
    fn open_file(&self, name: &OsStr) -> Result<(), SessionIoError> {
        let path = self.path.join(name);
        let metadata =
            std::fs::symlink_metadata(&path).map_err(|error| SessionIoError::from_io(&error))?;
        if !metadata.file_type().is_file() {
            return Err(SessionIoError::NotARegularFile);
        }
        File::open(path)
            .map(|_| ())
            .map_err(|error| SessionIoError::from_io(&error))
    }
}

#[cfg(unix)]
fn errno_to_io(error: rustix::io::Errno) -> io::Error {
    io::Error::from_raw_os_error(error.raw_os_error())
}

impl SessionIoError {
    #[cfg(unix)]
    fn from_raw_os_error(code: i32) -> Self {
        match io::Error::from_raw_os_error(code).kind() {
            io::ErrorKind::PermissionDenied => Self::PermissionDenied,
            io::ErrorKind::InvalidInput => Self::NotARegularFile,
            _ if code == rustix::io::Errno::LOOP.raw_os_error() => Self::NotARegularFile,
            _ => Self::Other,
        }
    }

    #[cfg(not(unix))]
    fn from_io(error: &io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::PermissionDenied => Self::PermissionDenied,
            io::ErrorKind::InvalidInput => Self::NotARegularFile,
            _ => Self::Other,
        }
    }
}

#[cfg(test)]
mod tests;
