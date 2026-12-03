//! Bounded metadata index and paged content types returned by execution-local reads.

use serde::{Deserialize, Serialize};

use crate::id::{TaskId, WorkspaceId};

/// Maximum bytes of text returned by one paged local context read.
pub const MAX_CONTEXT_PAGE_BYTES: usize = 64 * 1024;
/// Maximum entries of each kind returned by the bounded local index.
pub const MAX_CONTEXT_INDEX_ENTRIES: usize = 512;

/// One prompt in the bounded local index: metadata only, never the body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextIndexPrompt {
    pub name: String,
    pub source: String,
    pub byte_length: u64,
}

/// One skill in the bounded local index: metadata only, never file bodies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextIndexSkill {
    pub name: String,
    pub sources: Vec<String>,
    pub description: String,
}

/// Bounded index returned by `myrlet context show`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextIndex {
    pub workspace_id: WorkspaceId,
    pub prompts: Vec<ContextIndexPrompt>,
    pub skills: Vec<ContextIndexSkill>,
    /// `true` when the entry or serialized-reply bound clipped either list.
    #[serde(default)]
    pub truncated: bool,
}

/// One bounded local page. `nextCursor` is opaque to the caller; the final page has
/// `nextCursor: null` and `done: true`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextPage {
    pub task_id: TaskId,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub text: String,
    pub done: bool,
    pub next_cursor: Option<String>,
}

/// Split `text` at a cursor into a UTF-8-boundary page no larger than
/// [`MAX_CONTEXT_PAGE_BYTES`].
pub fn page_text(
    text: &str,
    cursor: Option<&str>,
) -> Result<(String, bool, Option<String>), String> {
    let start = match cursor {
        Some(raw) => raw
            .parse::<usize>()
            .map_err(|_| "cursor is not a valid page offset".to_string())?,
        None => 0,
    };
    if start > text.len() || !text.is_char_boundary(start) {
        return Err("cursor is not a valid page boundary".to_string());
    }
    let mut end = (start + MAX_CONTEXT_PAGE_BYTES).min(text.len());
    while end > start && !text.is_char_boundary(end) {
        end -= 1;
    }
    let done = end >= text.len();
    let next = (!done).then(|| end.to_string());
    Ok((text[start..end].to_string(), done, next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_end_on_utf8_boundaries_and_report_the_final_page() {
        let text = "a".repeat(MAX_CONTEXT_PAGE_BYTES - 1) + "é";
        let (page, done, cursor) = page_text(&text, None).unwrap();
        assert!(!done);
        assert!(page.is_char_boundary(page.len()));
        let (tail, done, cursor2) = page_text(&text, cursor.as_deref()).unwrap();
        assert!(done);
        assert_eq!(cursor2, None);
        assert_eq!(format!("{page}{tail}"), text);
    }
}
