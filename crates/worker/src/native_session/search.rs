//! Bounded search over one Harness layout: candidate matching, completeness, ambiguity, and
//! outcome precedence.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::dir::{Dir, Entry, EntryKind, Enumerator, Incomplete, OpenFileError, OpenedFile};
use super::{ResolveError, ResolvedSession, SessionIoError};
use crate::harness::Layout;

/// Total directory entries one resolution may examine. The budget is consumed while
/// enumerating, so it bounds filesystem work and memory, not just the matching loop.
pub(super) const MAX_ENTRIES: usize = 20_000;

/// One matching file and whether it is openable. `None` means it was opened as a regular
/// readable file and dropped; `Some` is the bounded reason it could not be.
struct Candidate {
    path: PathBuf,
    unreadable: Option<SessionIoError>,
}

/// One resolution's budget and results.
pub(super) struct Search<'a> {
    layout: Layout,
    session_id: &'a str,
    pub(super) budget: usize,
    /// Entries actually read from directories, including one lookahead read per directory.
    pub(super) examined: usize,
    /// The search stopped before it could enumerate everything in scope.
    pub(super) incomplete: bool,
    found: Vec<Candidate>,
}

impl<'a> Search<'a> {
    pub(super) fn new(layout: Layout, session_id: &'a str) -> Self {
        Self {
            layout,
            session_id,
            budget: MAX_ENTRIES,
            examined: 0,
            incomplete: false,
            found: Vec::new(),
        }
    }

    /// Search `root` for the Session and report the outcome.
    ///
    /// Outcome precedence: proven ambiguity first, then an incomplete search, then a single
    /// unreadable candidate, then a completed negative.
    pub(super) fn run(
        mut self,
        root: &Dir,
        task_dir: &Path,
    ) -> Result<ResolvedSession, ResolveError> {
        match self.layout {
            Layout::Pi | Layout::Claude => match cwd_directory(self.layout, task_dir) {
                Some(directory) => match root.open_child(OsStr::new(&directory)) {
                    // A missing or non-directory cwd path is a complete negative: the
                    // Harness writes Sessions only under its own working directory.
                    Ok(Some(dir)) => self.scan_dir(&dir),
                    Ok(None) => {}
                    Err(Incomplete) => self.incomplete = true,
                },
                // A Task directory that cannot be encoded cannot name a Session.
                None => self.incomplete = true,
            },
            Layout::Codex => self.scan_codex(root),
        }
        self.finish()
    }

    /// Scan one directory for a strictly matching regular file.
    pub(super) fn scan_dir(&mut self, dir: &Dir) {
        let mut entries = match dir.enumerate() {
            Ok(entries) => entries,
            Err(Incomplete) => {
                self.incomplete = true;
                return;
            }
        };
        loop {
            if self.done() {
                return;
            }
            if self.budget == 0 {
                // One lookahead read distinguishes an exhausted directory from a truncated
                // search without enumerating anything else.
                if self.advance(&mut entries).is_some() {
                    self.incomplete = true;
                }
                return;
            }
            let Some(item) = self.advance(&mut entries) else {
                return;
            };
            self.budget -= 1;
            let entry = match item {
                Ok(entry) => entry,
                Err(Incomplete) => {
                    self.incomplete = true;
                    return;
                }
            };
            if !name_matches(self.layout, &entry.name, self.session_id) {
                continue;
            }
            // A known regular file and an unknown type are both resolved by the same safe
            // open, which rejects directories, symlinks and other non-regular entries.
            if matches!(entry.kind, EntryKind::File | EntryKind::Unknown) {
                self.consider(dir, &entry.name);
            }
        }
    }

    /// Open one matching name and record the candidate.
    ///
    /// This is also the DT_UNKNOWN path: the enumeration only says "not obviously a
    /// directory or symlink", and the no-follow open decides whether it is a regular file.
    pub(super) fn consider(&mut self, dir: &Dir, name: &str) {
        match dir.open_file(OsStr::new(name)) {
            Ok(OpenedFile::Regular) => self.push(dir, name, None),
            Ok(OpenedFile::NotRegular) => {}
            // The entry we matched disappeared before it could be read; the search can no
            // longer be treated as complete.
            Err(OpenFileError::Vanished) => self.incomplete = true,
            Err(OpenFileError::Unreadable(reason)) => self.push(dir, name, Some(reason)),
        }
    }

    fn push(&mut self, dir: &Dir, name: &str, unreadable: Option<SessionIoError>) {
        if self.found.len() < 2 {
            self.found.push(Candidate {
                path: dir.path().join(name),
                unreadable,
            });
        }
    }

    /// Read one entry, counting it toward the bounded-work evidence.
    fn advance(&mut self, entries: &mut Enumerator) -> Option<Result<Entry, Incomplete>> {
        let item = entries.next();
        if item.is_some() {
            self.examined += 1;
        }
        item
    }

    fn done(&self) -> bool {
        self.found.len() > 1
    }

    /// Codex: descend the numeric date partitions, newest first, and scan each day.
    pub(super) fn scan_codex(&mut self, root: &Dir) {
        for year in self.date_names(root, 4) {
            let Some(year) = self.open_date(root, &year) else {
                continue;
            };
            for month in self.date_names(&year, 2) {
                let Some(month) = self.open_date(&year, &month) else {
                    continue;
                };
                for day in self.date_names(&month, 2) {
                    let Some(day) = self.open_date(&month, &day) else {
                        continue;
                    };
                    self.scan_dir(&day);
                    if self.done() {
                        return;
                    }
                }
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

    /// Numeric `YYYY`/`MM`/`DD` child names, newest first, bounded by the shared budget.
    fn date_names(&mut self, dir: &Dir, length: usize) -> Vec<String> {
        let mut entries = match dir.enumerate() {
            Ok(entries) => entries,
            Err(Incomplete) => {
                self.incomplete = true;
                return Vec::new();
            }
        };
        let mut names = Vec::new();
        loop {
            if self.budget == 0 {
                if self.advance(&mut entries).is_some() {
                    self.incomplete = true;
                }
                break;
            }
            let Some(item) = self.advance(&mut entries) else {
                break;
            };
            self.budget -= 1;
            let entry = match item {
                Ok(entry) => entry,
                Err(Incomplete) => {
                    self.incomplete = true;
                    break;
                }
            };
            if !is_date_component(&entry.name, length) {
                continue;
            }
            // Directories, and unknown types that the safe directory open will resolve.
            if matches!(entry.kind, EntryKind::Dir | EntryKind::Unknown) {
                names.push(entry.name);
            }
        }
        names.sort_by(|a, b| b.cmp(a));
        names
    }

    pub(super) fn finish(self) -> Result<ResolvedSession, ResolveError> {
        match self.found.len() {
            // Proven ambiguity takes precedence over incompleteness.
            _ if self.found.len() > 1 => Err(ResolveError::Ambiguous),
            0 if self.incomplete => Err(ResolveError::Incomplete),
            0 => Err(ResolveError::NotFound),
            1 => {
                // An incomplete search cannot prove this is the only Session, even when the
                // one candidate is unreadable.
                if self.incomplete {
                    return Err(ResolveError::Incomplete);
                }
                let candidate = self.found.into_iter().next().expect("one candidate");
                if let Some(reason) = candidate.unreadable {
                    return Err(ResolveError::NotReadable(reason));
                }
                Ok(ResolvedSession {
                    session_id: self.session_id.to_owned(),
                    path: candidate.path,
                })
            }
            _ => unreachable!("length checked above"),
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
