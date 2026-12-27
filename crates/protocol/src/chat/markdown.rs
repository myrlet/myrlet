use std::collections::HashSet;

use super::{MentionTarget, SpaceMessageValidationError, MAX_SPACE_MESSAGE_MENTIONS};
use crate::id::TaskId;
use crate::role::RoleName;
use crate::task::is_task_handle;

/// Strip CommonMark blockquote container prefixes (`>` with an optional following space).
fn strip_blockquote_prefixes(mut line: &[u8]) -> &[u8] {
    loop {
        let mut cursor = 0;
        let mut spaces = 0;
        while cursor < line.len() && line[cursor] == b' ' && spaces < 3 {
            cursor += 1;
            spaces += 1;
        }
        if cursor < line.len() && line[cursor] == b'>' {
            let mut next = cursor + 1;
            if next < line.len() && matches!(line[next], b' ' | b'\t') {
                next += 1;
            }
            line = &line[next..];
            continue;
        }
        return line;
    }
}

/// Opening fence on one line after stripping blockquote and list-container prefixes.
fn fence_open_on_line(line: &[u8]) -> Option<(u8, usize)> {
    let line = strip_blockquote_prefixes(line);
    let mut cursor = 0;
    while cursor < line.len() && line[cursor] == b' ' && cursor < 4 {
        cursor += 1;
    }
    if cursor > 3 {
        return None;
    }
    // A fence may open as the first block of a bullet or ordered list item.
    let mut after_container = cursor;
    if cursor < line.len()
        && matches!(line[cursor], b'-' | b'+' | b'*')
        && line
            .get(cursor + 1)
            .is_some_and(|byte| matches!(byte, b' ' | b'\t'))
    {
        after_container = cursor + 2;
    } else {
        let mut digits = cursor;
        while digits < line.len() && line[digits].is_ascii_digit() && digits - cursor < 9 {
            digits += 1;
        }
        if digits > cursor
            && digits < line.len()
            && matches!(line[digits], b'.' | b')')
            && line
                .get(digits + 1)
                .is_some_and(|byte| matches!(byte, b' ' | b'\t'))
        {
            after_container = digits + 2;
        }
    }
    let mut fence_start = after_container;
    while fence_start < line.len() && line[fence_start] == b' ' && fence_start - after_container < 4
    {
        fence_start += 1;
    }
    let fence = *line.get(fence_start)?;
    if fence != b'`' && fence != b'~' {
        return None;
    }
    let mut fence_len = 0;
    while fence_start + fence_len < line.len() && line[fence_start + fence_len] == fence {
        fence_len += 1;
    }
    if fence_len < 3 {
        return None;
    }
    let info = &line[fence_start + fence_len..];
    let info = info.strip_suffix(b"\r").unwrap_or(info);
    if fence == b'`' && info.contains(&b'`') {
        return None;
    }
    Some((fence, fence_len))
}

/// Whether one line closes the open fence, allowing blockquote/list container indentation.
fn fence_close_on_line(line: &[u8], fence: u8, min_len: usize) -> bool {
    let line = strip_blockquote_prefixes(line);
    let mut cursor = 0;
    while cursor < line.len() && matches!(line[cursor], b' ' | b'\t') {
        cursor += 1;
    }
    let mut closing_len = 0;
    while cursor + closing_len < line.len() && line[cursor + closing_len] == fence {
        closing_len += 1;
    }
    if closing_len < min_len {
        return false;
    }
    let rest = &line[cursor + closing_len..];
    let rest = rest.strip_suffix(b"\r").unwrap_or(rest);
    rest.iter().all(|&byte| matches!(byte, b' ' | b'\t'))
}

/// Mark every byte inside a fenced code block, including blockquote- and list-nested fences.
fn fenced_code_mask(bytes: &[u8]) -> Vec<bool> {
    let mut ignored = vec![false; bytes.len()];
    let mut line_start = 0;
    let mut fence: Option<(u8, usize)> = None;
    while line_start < bytes.len() {
        let line_end = bytes[line_start..]
            .iter()
            .position(|&byte| byte == b'\n')
            .map(|offset| line_start + offset)
            .unwrap_or(bytes.len());
        let include_newline = (line_end + usize::from(line_end < bytes.len())).min(bytes.len());
        let line = &bytes[line_start..line_end];
        if let Some((opened, opened_len)) = fence {
            for slot in &mut ignored[line_start..include_newline] {
                *slot = true;
            }
            if fence_close_on_line(line, opened, opened_len) {
                fence = None;
            }
        } else if let Some((opened, opened_len)) = fence_open_on_line(line) {
            for slot in &mut ignored[line_start..include_newline] {
                *slot = true;
            }
            fence = Some((opened, opened_len));
        }
        line_start = include_newline;
    }
    ignored
}

/// Return the index just past an inline code span starting with the backtick run at `start`.
fn inline_code_span_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut opening_len = 0;
    while start + opening_len < bytes.len() && bytes[start + opening_len] == b'`' {
        opening_len += 1;
    }
    let mut cursor = start + opening_len;
    while cursor < bytes.len() {
        if bytes[cursor] != b'`' {
            cursor += 1;
            continue;
        }
        let mut run = 0;
        while cursor + run < bytes.len() && bytes[cursor + run] == b'`' {
            run += 1;
        }
        if run == opening_len {
            return Some(cursor + run);
        }
        cursor += run;
    }
    None
}

/// Return the index just past a Markdown inline link destination starting at `open_paren`.
fn link_destination_end(bytes: &[u8], open_paren: usize) -> Option<usize> {
    let mut cursor = open_paren;
    let mut depth = 0usize;
    while cursor < bytes.len() {
        match bytes[cursor] {
            b'\\' => cursor = (cursor + 2).min(bytes.len()),
            b'(' => {
                depth += 1;
                cursor += 1;
            }
            b')' => {
                depth = depth.checked_sub(1)?;
                cursor += 1;
                if depth == 0 {
                    return Some(cursor);
                }
            }
            b'\n' => return None,
            _ => cursor += 1,
        }
    }
    None
}

/// Return the index just past an autolink `<https://...>` or `<mailto:...>` target.
fn autolink_end(bytes: &[u8], open_angle: usize) -> Option<usize> {
    let rest = &bytes[open_angle + 1..];
    let offset = rest
        .iter()
        .position(|&byte| byte == b'>' || byte == b'\n')?;
    if rest[offset] != b'>' {
        return None;
    }
    let inner = &rest[..offset];
    if inner.is_empty()
        || inner
            .iter()
            .any(|byte| byte.is_ascii_whitespace() || *byte == b'<')
    {
        return None;
    }
    if inner.contains(&b':') || inner.contains(&b'@') {
        Some(open_angle + 1 + offset + 1)
    } else {
        None
    }
}

/// Return the index just past a bare http(s)/mailto URL so its destination is not prose.
fn bare_url_end(bytes: &[u8], start: usize) -> Option<usize> {
    let rest = &bytes[start..];
    let matches_scheme = rest.starts_with(b"https://")
        || rest.starts_with(b"http://")
        || rest.starts_with(b"mailto:");
    if !matches_scheme {
        return None;
    }
    let mut cursor = start;
    while cursor < bytes.len()
        && !bytes[cursor].is_ascii_whitespace()
        && !matches!(bytes[cursor], b'<' | b'>' | b'"' | b'\'')
    {
        cursor += 1;
    }
    Some(cursor)
}

/// Parse the supported explicit mention tokens out of Markdown.
///
/// Only `@task:<id>`, `@role:<name>`, `@<non-reserved-handle>`, `@owner`, `@admin`, and the
/// rejected `@all` are recognized outside fenced code blocks (including blockquote/list
/// containers), inline backtick spans, escaped tokens, link destinations, autolinks, and bare
/// URLs. A mention starts at a token boundary so ordinary email addresses are ignored;
/// repeated identical targets are deduplicated and at most [`MAX_SPACE_MESSAGE_MENTIONS`]
/// unique targets are accepted.
pub fn parse_mentions(markdown: &str) -> Result<Vec<MentionTarget>, SpaceMessageValidationError> {
    let bytes = markdown.as_bytes();
    let ignored = fenced_code_mask(bytes);
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut index = 0;
    while index < bytes.len() {
        if ignored[index] {
            index += 1;
            continue;
        }
        if bytes[index] == b'\\' {
            if bytes.get(index + 1).is_some_and(u8::is_ascii_punctuation) {
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        if bytes[index] == b'`' {
            let mut run_end = index;
            while run_end < bytes.len() && bytes[run_end] == b'`' {
                run_end += 1;
            }
            if let Some(after_span) = inline_code_span_end(bytes, index) {
                index = after_span;
            } else {
                index = run_end;
            }
            continue;
        }
        if bytes[index] == b'<' {
            if let Some(after_autolink) = autolink_end(bytes, index) {
                index = after_autolink;
                continue;
            }
        }
        if bytes[index] == b']' && bytes.get(index + 1) == Some(&b'(') {
            if let Some(after_destination) = link_destination_end(bytes, index + 1) {
                index = after_destination;
                continue;
            }
        }
        if let Some(after_url) = bare_url_end(bytes, index) {
            index = after_url;
            continue;
        }
        if bytes[index] != b'@' {
            index += 1;
            continue;
        }
        let boundary = index == 0
            || !(bytes[index - 1].is_ascii_alphanumeric()
                || matches!(bytes[index - 1], b'_' | b'-' | b'.'));
        if !boundary {
            index += 1;
            continue;
        }
        let start = index + 1;
        if bytes[start..].starts_with(b"role:") {
            let name_start = start + "role:".len();
            let mut name_end = name_start;
            while name_end < bytes.len()
                && (bytes[name_end].is_ascii_alphanumeric()
                    || matches!(bytes[name_end], b'.' | b'_' | b'-'))
            {
                name_end += 1;
            }
            while name_end > name_start && bytes[name_end - 1] == b'.' {
                name_end -= 1;
            }
            let role = RoleName::new(&markdown[name_start..name_end])
                .map_err(|_| SpaceMessageValidationError::InvalidRoleMention)?;
            let target = MentionTarget::Role(role);
            let key = target.target();
            if seen.insert(key) {
                found.push(target);
            }
            index = name_end;
            continue;
        }
        let mut end = start;
        while end < bytes.len()
            && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'-' | b'_' | b':'))
        {
            end += 1;
        }
        if end == start {
            index += 1;
            continue;
        }
        // Probe an `@handle` immediately followed by a dotted domain-like suffix as
        // ordinary text rather than a mention.
        if bytes.get(end) == Some(&b'.')
            && bytes.get(end + 1).is_some_and(u8::is_ascii_alphanumeric)
        {
            index = end;
            continue;
        }
        let raw = &markdown[start..end];
        let raw = if raw == "task:" {
            raw
        } else {
            raw.trim_end_matches(':')
        };
        let target = match raw {
            "all" => return Err(SpaceMessageValidationError::BroadcastNotAllowed),
            "owner" => MentionTarget::Owner,
            "admin" => MentionTarget::Admin,
            _ => {
                if let Some(rest) = raw.strip_prefix("task:") {
                    MentionTarget::Task(
                        TaskId::new(rest)
                            .map_err(|_| SpaceMessageValidationError::InvalidTaskMention)?,
                    )
                } else if is_task_handle(raw) {
                    MentionTarget::Handle(raw.to_owned())
                } else {
                    index = end;
                    continue;
                }
            }
        };
        let key = target.target();
        if seen.insert(key) {
            found.push(target);
        }
        index = end;
    }
    if found.len() > MAX_SPACE_MESSAGE_MENTIONS {
        return Err(SpaceMessageValidationError::TooManyMentions);
    }
    Ok(found)
}
