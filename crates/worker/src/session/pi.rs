//! Pi native Sessions: `<root>/<cwd-bucket>/<timestamp>_<sessionId>.jsonl`
//! (`harness-integration.md#native-sessions`).
//!
//! A Pi Session is bound to the working directory it was created in: restoring one from a
//! different directory runs its tools in the old directory, and `--session-id` from another
//! directory silently creates a duplicate Session. Myrlet therefore never restores a Pi
//! Session across Task directories. It still locates the file to distinguish "not found"
//! from "found but CWD-incompatible" for diagnostics; a found, readable Session whose header
//! names the new Task directory is the only case that could ever restore, which in practice
//! never happens because every Task gets a new directory.

use std::path::Path;

use super::scan::{cwd_of, first_json_record, id_of, inside_root, walk, Visit};
use super::SessionOutcome;

pub(super) fn resolve(root: &Path, session_id: &str, task_dir: &Path) -> SessionOutcome {
    let suffix = format!("_{session_id}.jsonl");
    let mut inaccessible = None;
    for visit in walk(root) {
        match visit {
            Visit::File(path)
                if path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.ends_with(&suffix)) =>
            {
                let Some(locator) = inside_root(root, &path) else {
                    continue;
                };
                let record = match first_json_record(&locator) {
                    Ok(record) => record,
                    Err(outcome @ SessionOutcome::NotFound) => {
                        let _ = outcome;
                        continue;
                    }
                    Err(outcome) => return outcome,
                };
                if id_of(&record) != Some(session_id) {
                    return SessionOutcome::Corrupted {
                        detail: format!(
                            "{} does not carry the requested Session ID",
                            locator.display()
                        ),
                    };
                }
                let session_cwd = cwd_of(&record);
                let same_directory = session_cwd
                    .as_deref()
                    .is_some_and(|cwd| same_path(Path::new(cwd), task_dir));
                if same_directory {
                    return SessionOutcome::Found;
                }
                return SessionOutcome::IncompatibleCwd { session_cwd };
            }
            Visit::File(_) => {}
            other => inaccessible = other.inaccessible(),
        }
    }
    inaccessible.unwrap_or(SessionOutcome::NotFound)
}

/// Compare two directories by canonical path, falling back to a textual comparison when
/// either cannot be canonicalized (a Session cwd may no longer exist).
fn same_path(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}
