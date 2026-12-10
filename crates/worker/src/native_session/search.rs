//! Bounded search over one Harness layout, and the resolution contract's outcome rules.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::dir::{Dir, Enumerator, Incomplete, Opened};
use super::{ResolveError, SessionIoError};
use crate::harness::Layout;

/// Total directory entries one resolution may examine. It is charged while enumerating.
pub(super) const MAX_ENTRIES: usize = 20_000;

/// One resolution's budget and results.
pub(super) struct Search<'a> {
    layout: Layout,
    session_id: &'a str,
    pub(super) budget: usize,
    incomplete: bool,
    /// Matched paths and, for a regular file, whether it was unreadable.
    found: Vec<(PathBuf, Option<SessionIoError>)>,
}

impl<'a> Search<'a> {
    pub(super) fn new(layout: Layout, session_id: &'a str) -> Self {
        Self {
            layout,
            session_id,
            budget: MAX_ENTRIES,
            incomplete: false,
            found: Vec::new(),
        }
    }

    /// Search `root` and report the outcome.
    ///
    /// Precedence: proven ambiguity, then an incomplete search, then a single unreadable
    /// candidate, then a completed negative.
    pub(super) fn run(mut self, root: &Dir, task_dir: &Path) -> Result<PathBuf, ResolveError> {
        match self.layout {
            // Claude Code names the file exactly, so no enumeration is needed.
            Layout::Claude => {
                if let Some(dir) = self.open_cwd(root, task_dir) {
                    self.consider(&dir, &format!("{}.jsonl", self.session_id), false);
                }
            }
            Layout::Pi => {
                if let Some(dir) = self.open_cwd(root, task_dir) {
                    self.scan_files(&dir);
                }
            }
            Layout::Codex => self.scan_codex(root),
        }
        self.finish()
    }

    fn open_cwd(&mut self, root: &Dir, task_dir: &Path) -> Option<Dir> {
        let Some(name) = cwd_directory(self.layout, task_dir) else {
            self.incomplete = true;
            return None;
        };
        match root.open_child(OsStr::new(&name)) {
            Ok(Some(dir)) => Some(dir),
            // Missing or not a directory: the Harness writes only here, so this is complete.
            Ok(None) => None,
            Err(Incomplete) => {
                self.incomplete = true;
                None
            }
        }
    }

    /// Scan one directory for a strictly matching regular file.
    fn scan_files(&mut self, dir: &Dir) {
        let Some(mut entries) = self.enumerate(dir) else {
            return;
        };
        loop {
            if self.done() {
                return;
            }
            let Some(name) = self.next_name(&mut entries) else {
                return;
            };
            if name_matches(self.layout, &name, self.session_id) {
                self.consider(dir, &name, true);
            }
        }
    }

    /// Record one matching candidate. `enumerated` says whether the name came from a
    /// directory listing (a vanished candidate leaves the search incomplete) or from a
    /// direct exact-name lookup (absence proves the search completed).
    pub(super) fn consider(&mut self, dir: &Dir, name: &str, enumerated: bool) {
        match dir.open_file(OsStr::new(name)) {
            Ok(Opened::Regular) => self.push(dir.path().join(name), None),
            Ok(Opened::NotRegular) => {}
            Ok(Opened::Unreadable(reason)) => self.push(dir.path().join(name), Some(reason)),
            // An enumerated candidate that disappeared can no longer be proven unique; an
            // absent direct lookup is a completed negative.
            Ok(Opened::Missing) => {
                if enumerated {
                    self.incomplete = true;
                }
            }
            // The entry's type could not be established, so completeness is unproven.
            Err(Incomplete) => self.incomplete = true,
        }
    }

    fn push(&mut self, path: PathBuf, unreadable: Option<SessionIoError>) {
        if self.found.len() < 2 {
            self.found.push((path, unreadable));
        }
    }

    fn done(&self) -> bool {
        self.found.len() > 1
    }

    /// Codex: descend the numeric `YYYY/MM/DD` partitions and scan each day. `depth` is
    /// 0 for a year, 1 for a month, 2 for a day.
    fn scan_codex(&mut self, root: &Dir) {
        self.scan_dates(root, 0);
    }

    fn scan_dates(&mut self, dir: &Dir, depth: usize) {
        const LENGTHS: [usize; 3] = [4, 2, 2];
        let Some(mut entries) = self.enumerate(dir) else {
            return;
        };
        loop {
            if self.done() {
                return;
            }
            let Some(name) = self.next_name(&mut entries) else {
                return;
            };
            if !is_component(&name, LENGTHS[depth]) {
                continue;
            }
            let Some(child) = self.open_date(dir, &name) else {
                continue;
            };
            if depth == 2 {
                self.scan_files(&child);
            } else {
                self.scan_dates(&child, depth + 1);
            }
        }
    }

    fn open_date(&mut self, parent: &Dir, name: &str) -> Option<Dir> {
        match parent.open_child(OsStr::new(name)) {
            Ok(Some(child)) => Some(child),
            // Vanished or not a directory: nothing to search there.
            Ok(None) => None,
            Err(Incomplete) => {
                self.incomplete = true;
                None
            }
        }
    }

    fn enumerate(&mut self, dir: &Dir) -> Option<Enumerator> {
        match dir.enumerate() {
            Ok(entries) => Some(entries),
            Err(Incomplete) => {
                self.incomplete = true;
                None
            }
        }
    }

    /// The next name, charged to the shared budget. One lookahead read distinguishes an
    /// exhausted directory from a truncated search.
    fn next_name(&mut self, entries: &mut Enumerator) -> Option<String> {
        if self.budget == 0 {
            if entries.next().is_some() {
                self.incomplete = true;
            }
            return None;
        }
        let item = entries.next()?;
        self.budget -= 1;
        match item {
            Ok(name) => Some(name),
            Err(Incomplete) => {
                self.incomplete = true;
                None
            }
        }
    }

    pub(super) fn finish(self) -> Result<PathBuf, ResolveError> {
        if self.found.len() > 1 {
            return Err(ResolveError::Ambiguous);
        }
        if self.incomplete {
            return Err(ResolveError::Incomplete);
        }
        match self.found.into_iter().next() {
            None => Err(ResolveError::NotFound),
            Some((path, None)) => Ok(path),
            Some((_, Some(reason))) => Err(ResolveError::NotReadable(reason)),
        }
    }
}

/// The Harness's cwd-encoded subdirectory, for the layouts that have one.
pub(super) fn cwd_directory(layout: Layout, task_dir: &Path) -> Option<String> {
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

/// Strict filename match. Anything else is an unrelated file, including a backup or copy
/// that merely contains the ID.
fn name_matches(layout: Layout, name: &str, session_id: &str) -> bool {
    match layout {
        // Pi: `<YYYY-MM-DDTHH-MM-SS-mmmZ>_<sessionId>.jsonl`.
        Layout::Pi => name
            .strip_suffix(&format!("_{session_id}.jsonl"))
            .is_some_and(is_pi_timestamp),
        // Claude Code is an exact filename and is never enumerated.
        Layout::Claude => false,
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
fn is_component(name: &str, length: usize) -> bool {
    name.len() == length && digits(name.as_bytes())
}
