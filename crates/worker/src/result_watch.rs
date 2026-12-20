//! Read-only access to the optional Harness-authored Markdown result file. The Worker
//! creates `worker/tasks/<taskId>/` but never creates, writes, or edits `result.md`.

use std::io::{self, Read};
use std::path::Path;

use crate::private_file::{open_private_readonly, unchanged};
use protocol::MAX_RESULT_BYTES;

/// One Worker-side reading of the Result file.
///
/// The distinction matters: only `Absent` or `Empty` may clear the Hub copy. A file that
/// could not be read safely, is oversized, is not UTF-8, or is being written right now is
/// `Unreadable`, because an unreadable file never proves that there is no Result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalResult {
    /// The file does not exist: no Result.
    Absent,
    /// The file exists and holds only whitespace: no Result.
    Empty,
    /// The file holds the current Markdown text.
    Content(String),
    /// The file could not be read safely; the Hub copy must be preserved.
    Unreadable,
}

impl LocalResult {
    /// Text the Hub should hold, or `None` when there is no Result.
    ///
    /// An `Unreadable` reading yields an error so the caller neither writes nor clears.
    pub fn content(&self) -> Result<Option<&str>, LocalResultError> {
        match self {
            Self::Absent | Self::Empty => Ok(None),
            Self::Content(text) => Ok(Some(text)),
            Self::Unreadable => Err(LocalResultError::Incomplete),
        }
    }
}

/// Read the current Result file, classifying absence separately from an unsafe read.
///
/// A missing file is the normal "no Result" case. Anything else that prevents a complete
/// read is `Unreadable`, so synchronization preserves whatever the Hub already holds.
///
/// A file still being written is also `Unreadable`, never a prefix of it. Its length and
/// modification time are captured before and after the text, and the bytes read must fill
/// exactly that length, so a write that lands while the file is being read is detected
/// rather than relayed. The next poll, once the Harness has stopped writing, then reads a
/// settled file whose checks agree and relays the complete text.
pub fn read_result(path: &Path) -> LocalResult {
    let read = || -> io::Result<LocalResult> {
        let file = open_private_readonly(path)?;
        let before = file.metadata()?;
        if !before.is_file() || before.len() > MAX_RESULT_BYTES as u64 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut text = String::new();
        (&file)
            .take(MAX_RESULT_BYTES as u64 + 1)
            .read_to_string(&mut text)?;
        classify_snapshot(text, &before, &file.metadata()?)
    };
    match read() {
        Ok(reading) => reading,
        Err(error) if error.kind() == io::ErrorKind::NotFound => LocalResult::Absent,
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "result file could not be read safely");
            LocalResult::Unreadable
        }
    }
}

/// Text represented by a local Result reading, or `None` when no content is present.
pub fn local_result_text(local: &LocalResult) -> Option<&str> {
    match local {
        LocalResult::Content(text) => Some(text),
        _ => None,
    }
}

/// Advisory Markdown feedback: never fatal, never blocks sync or Finish.
pub fn check_markdown(local: &LocalResult) -> Vec<String> {
    match local {
        LocalResult::Unreadable => {
            vec!["the result file could not be read safely; the Hub copy is preserved".into()]
        }
        LocalResult::Absent | LocalResult::Empty => Vec::new(),
        LocalResult::Content(text) => {
            let mut warnings = Vec::new();
            if !text.starts_with('#') {
                warnings.push("the result does not start with a Markdown heading".into());
            }
            if text.lines().count() > 5_000 {
                warnings.push("the result is unusually long (over 5000 lines)".into());
            }
            warnings
        }
    }
}

/// Failure to establish the local Result value.
#[derive(Debug, thiserror::Error)]
pub enum LocalResultError {
    #[error("the local result file could not be read completely")]
    Incomplete,
}

fn classify_snapshot(
    text: String,
    before: &std::fs::Metadata,
    after: &std::fs::Metadata,
) -> io::Result<LocalResult> {
    if text.len() > MAX_RESULT_BYTES
        || text.len() as u64 != before.len()
        || !unchanged(before, after)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(if text.trim().is_empty() {
        LocalResult::Empty
    } else {
        LocalResult::Content(text)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn result_check_warns_on_plain_or_oversized_markdown_only_when_present() {
        assert!(local_result_text(&LocalResult::Absent).is_none());
        assert!(check_markdown(&LocalResult::Empty).is_empty());
        assert_eq!(
            check_markdown(&LocalResult::Content("plain result".into())),
            vec!["the result does not start with a Markdown heading".to_owned()]
        );
        assert!(check_markdown(&LocalResult::Content("# Heading\nbody".into())).is_empty());
        let long = format!("# Heading\n{}", "line\n".repeat(5_001));
        assert_eq!(
            check_markdown(&LocalResult::Content(long)),
            vec!["the result is unusually long (over 5000 lines)".to_owned()]
        );
        assert_eq!(
            check_markdown(&LocalResult::Unreadable),
            vec!["the result file could not be read safely; the Hub copy is preserved".to_owned()]
        );
        assert_eq!(
            local_result_text(&LocalResult::Content("text".into())),
            Some("text")
        );
    }

    #[test]
    fn result_read_refuses_a_file_still_being_written() {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"first").unwrap();
        let before = file.metadata().unwrap();
        let text = "first".to_owned();
        file.write_all(b" second").unwrap();
        let after = file.metadata().unwrap();
        // The first read filled the original length, but the file grew before the final stat.
        assert_eq!(
            classify_snapshot(text.clone(), &before, &after)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        // Even stable metadata cannot make a short read a complete Result.
        assert_eq!(
            classify_snapshot(text, &after, &after).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
