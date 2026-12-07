//! Claude Code native Sessions: `<root>/<cwd-slug>/<sessionId>.jsonl`
//! (`harness-integration.md#native-sessions`).
//!
//! The cwd slug is derivable but the Worker never needs to derive it: a bounded walk finds a
//! file named exactly `<sessionId>.jsonl`. Its first record that carries a Session ID must
//! carry this one; leading records without one (`summary`, `file-history-snapshot`) are
//! skipped.

use std::path::Path;

use super::scan::{first_identified_record, id_of, inside_root, walk, Visit};
use super::SessionOutcome;

pub(super) fn resolve(root: &Path, session_id: &str) -> SessionOutcome {
    let file_name = format!("{session_id}.jsonl");
    let mut inaccessible = None;
    for visit in walk(root) {
        match visit {
            Visit::File(path)
                if path.file_name().and_then(|name| name.to_str()) == Some(file_name.as_str()) =>
            {
                let Some(locator) = inside_root(root, &path) else {
                    continue;
                };
                match first_identified_record(&locator) {
                    Ok(record) => {
                        if id_of(&record) != Some(session_id) {
                            return SessionOutcome::Corrupted {
                                detail: format!(
                                    "{} does not carry the requested Session ID",
                                    locator.display()
                                ),
                            };
                        }
                        return SessionOutcome::Found;
                    }
                    Err(outcome @ SessionOutcome::NotFound) => {
                        // Vanished between listing and reading; keep looking.
                        let _ = outcome;
                    }
                    Err(outcome) => return outcome,
                }
            }
            Visit::File(_) => {}
            other => inaccessible = other.inaccessible(),
        }
    }
    inaccessible.unwrap_or(SessionOutcome::NotFound)
}
