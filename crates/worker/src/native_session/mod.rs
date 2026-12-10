//! Bounded, read-only location of one native Harness Session file.
//!
//! Myrlet never manages Session persistence: the operator installs and stores the Harness
//! however they choose and names that Session root in `worker.yaml`. This module resolves the
//! file the Task's own native Session ID names, confirms it can be opened for reading, and
//! stops — it never reads a record, never writes or deletes a native file, and never falls
//! back to modification time or an unrelated Session.
//!
//! **Attribution.** The native Session ID is the only owner signal.
//! - Claude Code names the file exactly (`<id>.jsonl` under the Task's cwd directory), so it
//!   is opened directly; no enumeration or ambiguity is possible.
//! - Pi prefixes a timestamp (`<timestamp>_<id>.jsonl`), so its cwd directory is enumerated
//!   with a strict filename check.
//! - Codex has no cwd component; its `sessionDir` `YYYY/MM/DD` partitions are enumerated and
//!   only `rollout-<timestamp>-<id>.jsonl` matches.
//!
//! Pi and Claude Code search only the directory the Harness derives from the Task's own
//! working directory; there is no whole-root fallback.
//!
//! **Safety.** Unix is the only supported Worker platform. The operator-supplied root is the
//! trust boundary: it is canonicalized and opened once, and descendants and the candidate file
//! are opened relative to directory descriptors with `O_NOFOLLOW`, never by a reopened path.
//! Enumeration is charged to a fixed entry budget and reads one entry at a time. A returned
//! path is a point-in-time observation, not a handle that guarantees a later open reaches the
//! same file. A symlink, directory, FIFO, device or other non-regular entry is never a
//! Session.
//!
//! **Outcomes.** Precedence is proven ambiguity, then incomplete search (budget or an
//! unreadable directory), then a single unreadable candidate, then a completed negative. An
//! incomplete search never reports success on an unproven unique candidate and never reports
//! a plain "not found".

mod dir;
mod search;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use crate::harness::HarnessKind;

use search::Search;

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
    /// More than one file matched within the authoritative scope. Proven ambiguity takes
    /// precedence over every other outcome.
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
    /// Any other I/O failure while opening.
    Other,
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
) -> Result<PathBuf, ResolveError> {
    let Some(session_id) = session_id else {
        return Err(ResolveError::NoSessionId);
    };
    if !safe_session_id(session_id) {
        return Err(ResolveError::UnsafeSessionId);
    }
    let root = dir::Dir::open_root(session_dir).map_err(|_| ResolveError::RootUnavailable)?;
    Search::new(kind.harness().session_layout, session_id).run(&root, task_dir)
}

/// Whether `value` is a safe native Session ID token. Claude Code uses it as a filename, so
/// it must not contain a separator or traversal; Pi and Codex only compare it as a suffix.
fn safe_session_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}
