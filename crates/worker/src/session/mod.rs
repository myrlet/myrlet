//! Read-only native Session resolution for a preferred native Session ID
//! (`harness-integration.md#native-sessions`).
//!
//! The Worker never writes, rewrites, migrates, or deletes native Session data, and it never
//! hands a resolved locator to the Harness as a storage override. It only asks: given an
//! authorized Session ID and this Executor's configured (or native-default) Session root, can
//! this Session be restored safely?
//!
//! The ID is validated again here because run-record Session IDs originate in untrusted
//! Harness output. It must be `[A-Za-z0-9_-]`, 1..=128 bytes and never start with `-`, so it is
//! always a safe, single path component.

mod claude;
mod codex;
mod pi;
mod scan;

use std::path::{Path, PathBuf};

use myrlet_protocol::{validate_preferred_session_id, ExecutorKind};

/// Maximum directory depth any lookup walks below the Session root.
const MAX_WALK_DEPTH: usize = 5;

/// Where one Executor keeps its native Sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRoot {
    /// Absolute Session root the lookup walks.
    pub path: PathBuf,
}

/// The outcome of resolving one preferred Session ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionOutcome {
    /// No readable Session with this ID exists under the root (confirmed absence).
    NotFound,
    /// A readable Session with this ID exists under the root.
    Found,
    /// A Session may exist but could not be read (permission or I/O error, or a search that
    /// could not cover the whole root).
    Inaccessible { detail: String },
    /// The Session exists but its header or first record cannot be parsed.
    Corrupted { detail: String },
    /// Pi only: the Session is bound to a different working directory than the new Task.
    IncompatibleCwd { session_cwd: Option<String> },
}

/// Resolve one preferred Session ID for `kind` read-only under `root`.
///
/// An invalid ID is reported as [`SessionOutcome::NotFound`]: it can never name a native
/// Session and must never be used as a path component or argv value. A non-UTF-8 ID can only
/// arise from untrusted data and is treated the same way.
pub fn resolve(
    kind: ExecutorKind,
    root: &SessionRoot,
    session_id: &str,
    task_dir: &Path,
) -> SessionOutcome {
    if validate_preferred_session_id(session_id).is_err() {
        return SessionOutcome::NotFound;
    }
    match kind {
        ExecutorKind::Claude => claude::resolve(&root.path, session_id),
        ExecutorKind::Codex => codex::resolve(&root.path, session_id),
        ExecutorKind::Pi => pi::resolve(&root.path, session_id, task_dir),
        ExecutorKind::Process => SessionOutcome::NotFound,
    }
}
