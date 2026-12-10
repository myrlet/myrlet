//! Evidence-based per-file line statistics for `fileChange` items.
//!
//! Counts describe one reported operation, never a net Git diff. Only complete evidence is
//! counted: a successful unified-diff hunk body, complete before/after texts, or the complete
//! content of a confirmed creation or deletion. Path-only changes, binary files, failed edits
//! and partial evidence stay unknown (`None`) rather than being invented.

use protocol::{FileAction, FileChange};

/// Number of logical lines in `text`. An empty string has zero; a final line without a
/// trailing newline counts once; a single empty line (`"\n"`) counts once.
pub(crate) fn count_lines(text: &str) -> u64 {
    if text.is_empty() {
        return 0;
    }
    let newlines = text.bytes().filter(|byte| *byte == b'\n').count() as u64;
    if text.ends_with('\n') {
        newlines
    } else {
        newlines + 1
    }
}

/// Counts for a single replacement: the removed text contributes to deletions and the new
/// text to additions. Both may be zero.
pub(crate) fn replacement_counts(old: &str, new: &str) -> (u64, u64) {
    (count_lines(new), count_lines(old))
}

/// One file parsed from a unified diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PatchStat {
    pub path: String,
    pub old_path: Option<String>,
    pub action: FileAction,
    pub added: u64,
    pub deleted: u64,
}

/// Count added and removed **hunk body** lines per file in a unified diff.
///
/// Hunk headers (`@@`), file headers (`---`/`+++`), context lines and newline markers do not
/// contribute. A replacement contributes to both sides. A `+++`/`---` line is never counted as
/// content, even though it starts with `+`/`-`.
pub(crate) fn patch_file_counts(patch: &str) -> Vec<PatchStat> {
    let mut files = Vec::new();
    let mut current: Option<PatchStat> = None;
    let mut in_hunk = false;
    for line in patch.lines() {
        if let Some(rest) = line.strip_prefix("@@") {
            let _ = rest;
            in_hunk = true;
            continue;
        }
        if let Some(rest) = line.strip_prefix("+++ ") {
            in_hunk = false;
            let path = normalize_diff_path(rest);
            if let Some(done) = current.take() {
                files.push(done);
            }
            current = Some(PatchStat {
                path,
                old_path: None,
                action: FileAction::Modify,
                added: 0,
                deleted: 0,
            });
            continue;
        }
        if let Some(rest) = line.strip_prefix("--- ") {
            // The `---` header may be `/dev/null` for a creation; the matching `+++` decides
            // the final path. Remember the old path for a rename.
            if let Some(stat) = &mut current {
                let old = normalize_diff_path(rest);
                if old != stat.path {
                    stat.old_path = Some(old);
                }
            }
            in_hunk = false;
            continue;
        }
        // `\ No newline at end of file` and diff metadata lines never contribute.
        if line.starts_with('\\') || !in_hunk {
            continue;
        }
        let Some(stat) = &mut current else {
            continue;
        };
        match line.as_bytes().first() {
            Some(b'+') => stat.added += 1,
            Some(b'-') => stat.deleted += 1,
            // Context lines (space) and an empty line inside a hunk are context.
            _ => {}
        }
    }
    if let Some(done) = current.take() {
        files.push(done);
    }
    for stat in &mut files {
        if stat.old_path.is_some() {
            stat.action = FileAction::Rename;
        } else if stat.added > 0 && stat.deleted == 0 {
            stat.action = FileAction::Create;
        } else if stat.deleted > 0 && stat.added == 0 {
            stat.action = FileAction::Delete;
        }
    }
    files
}

/// Count added and removed **hunk body** lines in a diff with no file headers.
///
/// Codex reports a per-file `diff` that contains only hunks (`@@ ... @@`); the path is carried
/// by the item's `path` field, so there is no `+++` header to attribute lines to. Only hunk
/// body lines count, and a replacement contributes to both sides.
pub(crate) fn hunk_body_counts(patch: &str) -> (u64, u64) {
    let mut added = 0;
    let mut deleted = 0;
    let mut in_hunk = false;
    for line in patch.lines() {
        if line.starts_with("@@") {
            in_hunk = true;
            continue;
        }
        if line.starts_with('\\') || !in_hunk {
            continue;
        }
        match line.as_bytes().first() {
            Some(b'+') => added += 1,
            Some(b'-') => deleted += 1,
            _ => {}
        }
    }
    (added, deleted)
}

/// Strip a `diff --git`-style prefix and a trailing tab timestamp from a diff path.
fn normalize_diff_path(raw: &str) -> String {
    let path = raw.split('\t').next().unwrap_or(raw).trim();
    let path = path.strip_prefix("b/").unwrap_or(path);
    let path = path.strip_prefix("a/").unwrap_or(path);
    path.to_owned()
}

/// Counts for a confirmed creation with complete content.
pub(crate) fn creation_counts(content: &str) -> Option<(u64, u64)> {
    Some((count_lines(content), 0))
}

/// Counts for a confirmed deletion with complete old content.
pub(crate) fn deletion_counts(content: &str) -> Option<(u64, u64)> {
    Some((0, count_lines(content)))
}

/// Evidence-based added/deleted counts for one file change, or `None` when evidence is
/// partial. Complete content yields creation or deletion counts; explicit replacements sum
/// the per-edit replacement counts.
pub(crate) fn change_counts(
    action: FileAction,
    edits: &[(String, String)],
    content: Option<&str>,
) -> Option<(u64, u64)> {
    if let Some(content) = content {
        return match action {
            FileAction::Create => creation_counts(content),
            FileAction::Delete => deletion_counts(content),
            _ => None,
        };
    }
    if edits.is_empty() {
        return None;
    }
    let mut added = 0;
    let mut deleted = 0;
    for (old, new) in edits {
        let (more_added, more_deleted) = replacement_counts(old, new);
        added += more_added;
        deleted += more_deleted;
    }
    Some((added, deleted))
}

/// Build one `FileChange` from optional counts; failures and partial evidence stay unknown.
pub(crate) fn file_change(
    path: impl Into<String>,
    action: FileAction,
    old_path: Option<String>,
    counts: Option<(u64, u64)>,
) -> FileChange {
    let (added_lines, deleted_lines) = match counts {
        Some((added, deleted)) => (Some(added), Some(deleted)),
        None => (None, None),
    };
    FileChange {
        path: path.into(),
        action,
        old_path,
        added_lines,
        deleted_lines,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logical_line_count_handles_empty_terminated_and_unterminated() {
        assert_eq!(count_lines(""), 0);
        assert_eq!(count_lines("\n"), 1);
        assert_eq!(count_lines("a"), 1);
        assert_eq!(count_lines("a\n"), 1);
        assert_eq!(count_lines("a\nb"), 2);
        assert_eq!(count_lines("a\nb\n"), 2);
        assert_eq!(count_lines("a\n\n"), 2);
    }

    #[test]
    fn replacement_contributes_to_both_sides() {
        assert_eq!(replacement_counts("old line", "new line"), (1, 1));
        assert_eq!(replacement_counts("", "new"), (1, 0));
        assert_eq!(replacement_counts("old\nmore", ""), (0, 2));
    }

    #[test]
    fn unified_diff_counts_only_hunk_body_lines_and_keeps_file_order() {
        let patch = "\
diff --git a/src/config.rs b/src/config.rs
--- a/src/config.rs
+++ b/src/config.rs
@@ -1,3 +1,4 @@
 context
-old
+new
+added
 context
\\ No newline at end of file
diff --git a/src/main.rs b/src/main.rs
--- a/src/main.rs
+++ b/src/main.rs
@@ -1 +1 @@
-a
+b
";
        let files = patch_file_counts(patch);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].path, "src/config.rs");
        assert_eq!((files[0].added, files[0].deleted), (2, 1));
        assert_eq!(files[1].path, "src/main.rs");
        assert_eq!((files[1].added, files[1].deleted), (1, 1));
    }

    #[test]
    fn creation_with_complete_content_counts_lines_and_zero_deletions() {
        assert_eq!(creation_counts("one\ntwo"), Some((2, 0)));
        assert_eq!(creation_counts(""), Some((0, 0)));
        assert_eq!(deletion_counts("one"), Some((0, 1)));
    }

    #[test]
    fn a_failed_or_partial_change_keeps_unknown_counts() {
        let change = file_change("a", FileAction::Modify, None, None);
        assert_eq!(change.added_lines, None);
        assert_eq!(change.deleted_lines, None);
        let zero = file_change("b", FileAction::Create, None, Some((0, 0)));
        assert_eq!(zero.added_lines, Some(0));
        assert_eq!(zero.deleted_lines, Some(0));
    }
}
