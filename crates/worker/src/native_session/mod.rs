//! Bounded, read-only location of one native Harness Session file.
//!
//! Myrlet never manages Session persistence: the operator installs and stores the Harness
//! however they choose and names that Session root in `worker.yaml`. This module resolves
//! exactly the file the Task's own native Session ID names, verifies the Worker can open it
//! for reading, and stops there — it never reads a record, never writes, renames, or deletes
//! a native file, and never falls back to modification time or an unrelated Session.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use crate::harness::{HarnessKind, Layout};

/// A Session file located under the configured root and confirmed openable for reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSession {
    pub session_id: String,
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
    /// No file under the root carries this Session ID within the bounded search.
    NotFound,
    /// More than one file matched, so Myrlet refuses to choose.
    Ambiguous,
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

impl SessionIoError {
    fn from_io(error: &io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::PermissionDenied => Self::PermissionDenied,
            io::ErrorKind::InvalidInput => Self::NotARegularFile,
            _ => Self::Other,
        }
    }
}

/// Total directory entries one resolution may examine. A Session beyond the budget is
/// reported `NotFound` instead of scanning without a bound.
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
    let root = canonical_root(session_dir).map_err(|_| ResolveError::RootUnavailable)?;
    let layout = kind.harness().sessions.layout;
    let mut search = Search {
        layout,
        session_id,
        budget: MAX_ENTRIES,
        found: Vec::new(),
    };

    // Search the Harness's own cwd-encoded directory first when it has one: that avoids
    // visiting unrelated Sessions at all. Fall back to a bounded walk only if it is empty.
    if let Some(directory) = cwd_directory(layout, task_dir) {
        search.list(&root.join(directory));
        if !search.found.is_empty() {
            return finish(kind, session_id, search.found);
        }
    }
    match layout {
        Layout::Pi | Layout::Claude => search.tree(&root, 2),
        Layout::Codex => search.numeric_dates(&root),
    }
    finish(kind, session_id, search.found)
}

fn finish(
    _kind: HarnessKind,
    session_id: &str,
    mut found: Vec<PathBuf>,
) -> Result<ResolvedSession, ResolveError> {
    match found.len() {
        0 => Err(ResolveError::NotFound),
        1 => {
            let path = found.remove(0);
            verify_readable(&path).map_err(ResolveError::NotReadable)?;
            Ok(ResolvedSession {
                session_id: session_id.to_owned(),
                path,
            })
        }
        _ => Err(ResolveError::Ambiguous),
    }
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

/// The configured root, canonicalized and confirmed to be a real directory.
fn canonical_root(session_dir: &Path) -> io::Result<PathBuf> {
    let root = session_dir.canonicalize()?;
    if !std::fs::metadata(&root)?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    Ok(root)
}

/// The Harness's cwd-encoded subdirectory, for the layouts that have one.
fn cwd_directory(layout: Layout, task_dir: &Path) -> Option<String> {
    let resolved = task_dir
        .canonicalize()
        .unwrap_or_else(|_| task_dir.to_path_buf());
    let text = resolved.to_str()?;
    Some(match layout {
        Layout::Pi => format!("--{}--", text.trim_start_matches('/').replace('/', "-")),
        Layout::Claude => text.replace(['/', '.', ' '], "-"),
        Layout::Codex => return None,
    })
}

/// File-name match for one Harness layout.
fn name_matches(layout: Layout, name: &str, session_id: &str) -> bool {
    match layout {
        // Pi: `<timestamp>_<sessionId>.jsonl`, or `--session-id`'s `<sessionId>.jsonl`.
        Layout::Pi => {
            name == format!("{session_id}.jsonl") || name.ends_with(&format!("_{session_id}.jsonl"))
        }
        // Claude Code: `<sessionId>.jsonl`.
        Layout::Claude => name == format!("{session_id}.jsonl"),
        // Codex: `rollout-<timestamp>-<sessionId>.jsonl`.
        Layout::Codex => {
            name.starts_with("rollout-") && name.ends_with(&format!("-{session_id}.jsonl"))
        }
    }
}

/// One bounded resolution's search state.
struct Search<'a> {
    layout: Layout,
    session_id: &'a str,
    budget: usize,
    found: Vec<PathBuf>,
}

impl Search<'_> {
    fn take(&mut self) -> bool {
        if self.budget == 0 {
            return false;
        }
        self.budget -= 1;
        true
    }

    /// Whether the search can stop: at most two matches are ever needed to report ambiguity.
    fn done(&self) -> bool {
        self.found.len() > 1
    }

    /// List one directory, keeping at most two matching regular files.
    fn list(&mut self, dir: &Path) {
        // Never follow a symlinked directory: a computed cwd path must not redirect the search.
        let Ok(metadata) = std::fs::symlink_metadata(dir) else {
            return;
        };
        if !metadata.file_type().is_dir() {
            return;
        }
        let Ok(read_dir) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in read_dir.flatten() {
            if !self.take() || self.done() {
                return;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if file_type.is_file() && name_matches(self.layout, &name, self.session_id) {
                self.found.push(entry.path());
            }
        }
    }

    /// Walk `root` and its descendants up to `depth` levels of subdirectories.
    fn tree(&mut self, root: &Path, depth: usize) {
        let Ok(read_dir) = std::fs::read_dir(root) else {
            return;
        };
        let mut subdirs = Vec::new();
        for entry in read_dir.flatten() {
            if !self.take() || self.done() {
                return;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if file_type.is_file() {
                if name_matches(self.layout, &name, self.session_id) {
                    self.found.push(entry.path());
                }
            } else if file_type.is_dir() && depth > 0 {
                subdirs.push(entry.path());
            }
        }
        for subdir in subdirs {
            self.tree(&subdir, depth - 1);
            if self.done() {
                return;
            }
        }
    }

    /// Walk Codex's numeric `YYYY/MM/DD` partitions, newest first.
    fn numeric_dates(&mut self, root: &Path) {
        for year in self.numeric_subdirs(root) {
            for month in self.numeric_subdirs(&year) {
                for day in self.numeric_subdirs(&month) {
                    self.list(&day);
                    if self.done() {
                        return;
                    }
                }
            }
        }
    }

    fn numeric_subdirs(&mut self, dir: &Path) -> Vec<PathBuf> {
        let Ok(read_dir) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut subdirs = Vec::new();
        for entry in read_dir.flatten() {
            if !self.take() {
                break;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if file_type.is_dir() && name.bytes().all(|byte| byte.is_ascii_digit()) {
                subdirs.push(entry.path());
            }
        }
        // Newest first: a just-finished Task is found without walking older history.
        subdirs.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
        subdirs
    }
}

/// Open the resolved file for reading without following a final symlink, then drop it.
fn verify_readable(path: &Path) -> Result<(), SessionIoError> {
    let directory = path.parent().ok_or(SessionIoError::Other)?;
    let name = path.file_name().ok_or(SessionIoError::Other)?;
    open_no_follow(directory, name).map(|_| ())
}

#[cfg(unix)]
fn open_no_follow(dir: &Path, name: &OsStr) -> Result<File, SessionIoError> {
    use rustix::fs::{open, openat, Mode, OFlags};
    let directory = open(
        dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|error| {
        SessionIoError::from_io(&io::Error::from_raw_os_error(error.raw_os_error()))
    })?;
    let file = openat(
        &directory,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|error| {
        SessionIoError::from_io(&io::Error::from_raw_os_error(error.raw_os_error()))
    })?;
    let file = File::from(file);
    if !file
        .metadata()
        .map_err(|_| SessionIoError::Other)?
        .is_file()
    {
        return Err(SessionIoError::NotARegularFile);
    }
    Ok(file)
}

#[cfg(not(unix))]
fn open_no_follow(dir: &Path, name: &OsStr) -> Result<File, SessionIoError> {
    let path = dir.join(name);
    let metadata = std::fs::symlink_metadata(&path).map_err(|_| SessionIoError::Other)?;
    if !metadata.file_type().is_file() {
        return Err(SessionIoError::NotARegularFile);
    }
    File::open(path).map_err(|error| SessionIoError::from_io(&error))
}

#[cfg(test)]
mod tests;
