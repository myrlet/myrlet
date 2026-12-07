//! Shared bounded, symlink-safe walk over a native Session root.
//!
//! Every lookup is read-only. A candidate Session file is only accepted when its canonical
//! path is still inside the canonical Session root, so a symlinked directory or file can
//! neither escape the root nor be mistaken for native Session data. The walk is bounded in
//! depth and visits at most [`MAX_VISITED_ENTRIES`] entries so a hostile or huge tree cannot
//! stall admission.

use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use super::{SessionOutcome, MAX_WALK_DEPTH};

/// Hard bound on entries visited while searching one root.
pub(super) const MAX_VISITED_ENTRIES: usize = 100_000;
/// Bytes read from the head of one candidate file; a transcript can be hundreds of MB.
const HEAD_BYTES: u64 = 4 * 1024 * 1024;
/// Non-empty records inspected at the head of one candidate file.
const HEAD_RECORDS: usize = 64;

/// One filesystem finding while walking: an error, or a candidate file to inspect.
pub(super) enum Visit {
    File(PathBuf),
    Error {
        path: PathBuf,
        error: std::io::Error,
    },
    /// The entry budget ran out before the whole tree was visited.
    Exhausted,
}

impl Visit {
    /// The outcome a non-file finding contributes when no Session is found.
    pub(super) fn inaccessible(&self) -> Option<SessionOutcome> {
        let detail = match self {
            Self::File(_) => return None,
            Self::Error { path, error } => format!("cannot read {}: {error}", path.display()),
            Self::Exhausted => format!(
                "the Session search stopped after {MAX_VISITED_ENTRIES} entries without finding it"
            ),
        };
        Some(SessionOutcome::Inaccessible { detail })
    }
}

/// Canonicalize `path` and confirm it is still inside the canonical `root`.
///
/// Returns `None` on any I/O error or when the canonical target escapes `root` (a symlink
/// that leaves the root, or a root that does not itself canonicalize). Callers treat `None`
/// as "not a usable native Session location" and continue.
pub(super) fn inside_root(root: &Path, path: &Path) -> Option<PathBuf> {
    let root = fs::canonicalize(root).ok()?;
    let target = fs::canonicalize(path).ok()?;
    target.starts_with(&root).then_some(target)
}

/// Walk `root` up to `depth` levels, yielding every regular file and every I/O error.
///
/// Symbolic links are never followed: a symlinked directory or file is skipped entirely. The
/// walk stops after [`MAX_VISITED_ENTRIES`] entries and then yields [`Visit::Exhausted`], so
/// an incomplete search is never mistaken for a confirmed absence.
pub(super) fn walk(root: &Path) -> Vec<Visit> {
    walk_within(root, MAX_VISITED_ENTRIES)
}

fn walk_within(root: &Path, mut budget: usize) -> Vec<Visit> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0_usize)];
    while let Some((dir, depth)) = stack.pop() {
        if budget == 0 {
            out.push(Visit::Exhausted);
            break;
        }
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                out.push(Visit::Error { path: dir, error });
                continue;
            }
        };
        for entry in entries {
            if budget == 0 {
                out.push(Visit::Exhausted);
                return out;
            }
            budget -= 1;
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    out.push(Visit::Error {
                        path: dir.clone(),
                        error,
                    });
                    continue;
                }
            };
            let path = entry.path();
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(error) => {
                    out.push(Visit::Error {
                        path: path.clone(),
                        error,
                    });
                    continue;
                }
            };
            // Never traverse a symlink: it could point outside the configured store.
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                if depth + 1 < MAX_WALK_DEPTH {
                    stack.push((path, depth + 1));
                }
            } else if file_type.is_file() {
                out.push(Visit::File(path));
            }
        }
    }
    out
}

/// The first non-empty record of a candidate file, parsed as JSON.
pub(super) fn first_json_record(path: &Path) -> Result<serde_json::Value, SessionOutcome> {
    let lines = head_lines(path)?;
    let Some(first) = lines.first() else {
        return Err(SessionOutcome::Corrupted {
            detail: format!("{} has no records", path.display()),
        });
    };
    serde_json::from_slice(first).map_err(|error| SessionOutcome::Corrupted {
        detail: format!("{} first record is not JSON: {error}", path.display()),
    })
}

/// The first record at the head of a candidate file that carries a Session ID. Records
/// without one (Claude's `summary` or `file-history-snapshot`) and unparsable lines are
/// skipped; the file is corrupted when no head record carries an ID.
pub(super) fn first_identified_record(path: &Path) -> Result<serde_json::Value, SessionOutcome> {
    let lines = head_lines(path)?;
    lines
        .iter()
        .filter_map(|line| serde_json::from_slice::<serde_json::Value>(line).ok())
        .find(|record| id_of(record).is_some())
        .ok_or_else(|| SessionOutcome::Corrupted {
            detail: format!(
                "no record among the first {} of {} carries a Session ID",
                lines.len(),
                path.display()
            ),
        })
}

/// Up to [`HEAD_RECORDS`] non-empty LF-framed lines from the first [`HEAD_BYTES`] of `path`,
/// as raw bytes (a non-UTF-8 byte only spoils its own line). A line cut by the byte bound is
/// dropped.
fn head_lines(path: &Path) -> Result<Vec<Vec<u8>>, SessionOutcome> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(SessionOutcome::NotFound)
        }
        Err(error) => {
            return Err(SessionOutcome::Inaccessible {
                detail: format!("cannot read {}: {error}", path.display()),
            })
        }
    };
    let mut reader = BufReader::new(file.take(HEAD_BYTES));
    let mut lines = Vec::new();
    while lines.len() < HEAD_RECORDS {
        let mut line = Vec::new();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(error) => {
                return Err(SessionOutcome::Inaccessible {
                    detail: format!("cannot read {}: {error}", path.display()),
                })
            }
        }
        let complete = line.last() == Some(&b'\n');
        if !complete && reader.get_ref().limit() == 0 {
            break; // cut by the byte bound
        }
        if !line.trim_ascii().is_empty() {
            lines.push(line.trim_ascii().to_vec());
        }
    }
    Ok(lines)
}

/// The recorded working directory in a Session header, if any.
pub(super) fn cwd_of(record: &serde_json::Value) -> Option<String> {
    record
        .get("cwd")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            record
                .get("payload")
                .and_then(|payload| payload.get("cwd"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
}

/// The Session ID carried by a header record, if any.
///
/// Claude's first record may be a `queue-operation` carrying `sessionId`, while a
/// `system/init` record carries `session_id`; Codex uses `payload.id` and Pi uses `id`.
pub(super) fn id_of(record: &serde_json::Value) -> Option<&str> {
    for key in ["id", "sessionId", "session_id"] {
        if let Some(value) = record.get(key).and_then(serde_json::Value::as_str) {
            return Some(value);
        }
    }
    let payload = record.get("payload")?;
    for key in ["id", "sessionId", "session_id"] {
        if let Some(value) = payload.get(key).and_then(serde_json::Value::as_str) {
            return Some(value);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exhausted_walk_is_reported_not_silent() {
        let temp = tempfile::tempdir().unwrap();
        for name in ["a", "b", "c", "d"] {
            fs::write(temp.path().join(name), "x").unwrap();
        }
        let visits = walk_within(temp.path(), 2);
        assert!(matches!(visits.last(), Some(Visit::Exhausted)));
        assert!(matches!(
            visits.last().unwrap().inaccessible(),
            Some(SessionOutcome::Inaccessible { .. })
        ));
        let complete = walk_within(temp.path(), 10);
        assert!(!complete
            .iter()
            .any(|visit| matches!(visit, Visit::Exhausted)));
    }

    #[test]
    fn only_the_head_is_read_and_a_later_bad_byte_is_harmless() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("s.jsonl");
        let mut bytes = b"{\"id\":\"s1\"}\n".to_vec();
        bytes.extend_from_slice(b"{\"text\":\"\xff\xfe\"}\n");
        fs::write(&path, &bytes).unwrap();
        assert_eq!(first_json_record(&path).unwrap()["id"], "s1");

        // A header line longer than the head bound is never read in full.
        let huge = temp.path().join("huge.jsonl");
        fs::write(&huge, vec![b'x'; HEAD_BYTES as usize + 16]).unwrap();
        assert!(matches!(
            first_json_record(&huge),
            Err(SessionOutcome::Corrupted { .. })
        ));
    }
}
