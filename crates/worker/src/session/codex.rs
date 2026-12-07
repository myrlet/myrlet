//! Codex native Sessions: `<root>/YYYY/MM/DD/rollout-*-<threadId>.jsonl`
//! (`harness-integration.md#native-sessions`).
//!
//! A bounded walk finds a file whose name ends `-<threadId>.jsonl`; the header record
//! (`session_meta`) carries the thread ID under `payload.id`.

use std::path::Path;

use super::scan::{first_json_record, id_of, inside_root, walk, Visit};
use super::SessionOutcome;

pub(super) fn resolve(root: &Path, session_id: &str) -> SessionOutcome {
    let suffix = format!("-{session_id}.jsonl");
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
                match first_json_record(&locator) {
                    Ok(record) => {
                        if id_of(&record) != Some(session_id) {
                            return SessionOutcome::Corrupted {
                                detail: format!(
                                    "{} does not carry the requested thread ID",
                                    locator.display()
                                ),
                            };
                        }
                        return SessionOutcome::Found;
                    }
                    Err(outcome @ SessionOutcome::NotFound) => {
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
