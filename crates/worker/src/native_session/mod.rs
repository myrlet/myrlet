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
//! opened once (after canonicalizing it), and every descendant directory and the final file
//! are opened relative to an open directory descriptor with no-follow semantics (`openat` +
//! `O_NOFOLLOW`). A path is never reopened by name to escape the root during a rename or
//! symlink race. The root's own ancestors are not re-walked descriptor by descriptor; the
//! root is trusted operator configuration. A returned [`ResolvedSession::path`] is a
//! point-in-time observation for display; it is not a handle that guarantees a later open of
//! that name reaches the same file.
//!
//! **Completeness.** Directory entries are enumerated one at a time and charged to a fixed
//! budget, so the budget bounds filesystem work and memory. A search that stops early
//! (budget) or cannot enumerate a directory (permission or I/O error) is *incomplete*.
//! Outcome precedence is: proven ambiguity, then incomplete, then a single unreadable
//! candidate, then a completed negative. An incomplete search never reports success on an
//! unproven unique candidate and never reports a plain "not found".

mod dir;
mod search;

#[cfg(test)]
mod tests;

use std::path::Path;

use crate::harness::HarnessKind;

use search::Search;

/// A Session file located under the configured root and confirmed openable for reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSession {
    pub session_id: String,
    /// A point-in-time observation. See the module docs.
    pub path: std::path::PathBuf,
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
    /// More than one file matched within the authoritative scope, so Myrlet refuses to
    /// choose. Proven ambiguity takes precedence over every other outcome.
    Ambiguous,
    /// The search could not complete (entry budget or an unreadable directory), so
    /// uniqueness could not be proven.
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

#[cfg(not(unix))]
impl SessionIoError {
    pub(super) fn from_io(error: &std::io::Error) -> Self {
        match error.kind() {
            std::io::ErrorKind::PermissionDenied => Self::PermissionDenied,
            std::io::ErrorKind::InvalidInput => Self::NotARegularFile,
            _ => Self::Other,
        }
    }
}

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
    let root = dir::Dir::open_root(session_dir).map_err(|_| ResolveError::RootUnavailable)?;
    Search::new(kind.harness().sessions.layout, session_id).run(&root, task_dir)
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
