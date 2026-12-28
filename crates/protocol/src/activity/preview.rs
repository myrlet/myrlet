//! Bounded UTF-8-safe previews for oversized reasoning text and tool output.

use super::{ReasoningData, ToolCallData, MAX_REASONING_TEXT_BYTES, MAX_TOOL_OUTPUT_PREVIEW_BYTES};

impl ReasoningData {
    /// Bound `text` to [`MAX_REASONING_TEXT_BYTES`] with a UTF-8-safe head and tail.
    ///
    /// Text within the limit is untouched. Oversized text keeps roughly half the budget at
    /// each end around an explicit truncation marker. This is idempotent for an already-bounded
    /// preview.
    pub fn bound_text(&mut self) {
        let Some(text) = self.text.as_ref() else {
            return;
        };
        if text.len() <= MAX_REASONING_TEXT_BYTES {
            return;
        }
        self.text = Some(truncate_head_tail(text, MAX_REASONING_TEXT_BYTES));
    }

    /// Re-fit `text` to at most `raw_budget` UTF-8 bytes while preserving the original text's
    /// head and tail and a single truncation marker.
    ///
    /// Returns `false` when the budget cannot even hold the explicit marker. Try each
    /// budget on a fresh clone of the [`Self::bound_text`] result: only text that
    /// exceeded the Worker limit can carry a truncation marker at this point.
    pub fn fit_text(&mut self, raw_budget: usize) -> bool {
        let Some(current) = self.text.as_ref() else {
            return true;
        };
        if current.len() <= raw_budget {
            return true;
        }
        let (head_source, tail_source, original_len) = self.fit_sources(current);
        let Some(preview) =
            render_output_preview(head_source, tail_source, original_len, raw_budget)
        else {
            return false;
        };
        self.text = Some(preview);
        true
    }

    /// Smallest raw preview budget that can hold the explicit truncation marker for the
    /// current text. Budgets below this return `false` from [`Self::fit_text`]; the Hub
    /// searches only the feasible range above it.
    pub fn minimum_text_budget(&self) -> Option<usize> {
        let current = self.text.as_ref()?;
        let (_, _, original_len) = self.fit_sources(current);
        Some(format!("\n... [truncated {original_len} bytes] ...\n").len())
    }

    fn fit_sources<'a>(&'a self, current: &'a str) -> (&'a str, &'a str, u64) {
        match split_output_preview(current, None) {
            Some(preview) if preview.2 > MAX_REASONING_TEXT_BYTES as u64 => preview,
            _ => (current, current, current.len() as u64),
        }
    }
}

impl ToolCallData {
    /// Bound `output` to [`MAX_TOOL_OUTPUT_PREVIEW_BYTES`] with a UTF-8-safe head and tail.
    ///
    /// Outputs within the limit are untouched. An oversized output keeps roughly half the
    /// budget at each end and reports `truncated: true` with the original byte count. This is
    /// idempotent for an already-bounded preview.
    pub fn bound_output_preview(&mut self) {
        let Some(output) = self.output.as_ref() else {
            return;
        };
        if output.len() <= MAX_TOOL_OUTPUT_PREVIEW_BYTES {
            return;
        }
        let original = self.original_output_bytes().unwrap_or(output.len() as u64);
        self.output = Some(truncate_head_tail(output, MAX_TOOL_OUTPUT_PREVIEW_BYTES));
        self.truncated = Some(true);
        self.original_bytes = Some(original);
    }

    /// The true original output byte count when known, otherwise the current output length.
    pub fn original_output_bytes(&self) -> Option<u64> {
        self.output.as_ref().map(|output| {
            self.original_bytes
                .unwrap_or(output.len() as u64)
                .max(output.len() as u64)
        })
    }

    /// Re-fit `output` to at most `raw_budget` UTF-8 bytes while preserving the original
    /// output's head and tail and a single truncation marker.
    ///
    /// Returns `false` when the budget cannot even hold the explicit marker. An already
    /// bounded preview is split back into its retained head and tail before re-rendering, so
    /// repeated guardrail passes never double-mark and keep the true `originalBytes`.
    pub fn fit_output_preview(&mut self, raw_budget: usize) -> bool {
        let Some(current) = self.output.as_ref() else {
            return true;
        };
        if current.len() <= raw_budget {
            return true;
        }
        let (head_source, tail_source, original_len) = self.fit_sources(current);
        let Some(preview) =
            render_output_preview(head_source, tail_source, original_len, raw_budget)
        else {
            return false;
        };
        self.output = Some(preview);
        self.truncated = Some(true);
        self.original_bytes = Some(original_len);
        true
    }

    /// Smallest raw preview budget that can hold the explicit truncation marker for the
    /// current true original byte count. Budgets below this return `false` from
    /// [`Self::fit_output_preview`]; the Hub searches only the feasible range above it.
    pub fn minimum_output_preview_budget(&self) -> Option<usize> {
        let current = self.output.as_ref()?;
        let (_, _, original_len) = self.fit_sources(current);
        Some(format!("\n... [truncated {original_len} bytes] ...\n").len())
    }

    fn fit_sources<'a>(&'a self, current: &'a str) -> (&'a str, &'a str, u64) {
        let split = if self.truncated == Some(true) {
            split_output_preview(current, self.original_bytes)
        } else {
            None
        };
        match split {
            Some((head, tail, original)) => (head, tail, original),
            None => {
                let original = self
                    .original_bytes
                    .unwrap_or(current.len() as u64)
                    .max(current.len() as u64);
                (current, current, original)
            }
        }
    }
}

const PREVIEW_MARKER_PREFIX: &str = "\n... [truncated ";
const PREVIEW_MARKER_SUFFIX: &str = " bytes] ...\n";

/// Split a previously rendered head+tail preview back into its retained head, retained tail,
/// and true original byte count. The marker's omitted count must agree with the retained
/// content so incidental marker-like text in the original output is not mistaken for ours.
pub(super) fn split_output_preview(
    output: &str,
    declared_original: Option<u64>,
) -> Option<(&str, &str, u64)> {
    let mut search = 0usize;
    while let Some(relative) = output[search..].find(PREVIEW_MARKER_PREFIX) {
        let start = search + relative;
        let count_start = start + PREVIEW_MARKER_PREFIX.len();
        if let Some(suffix_relative) = output[count_start..].find(PREVIEW_MARKER_SUFFIX) {
            let count_end = count_start + suffix_relative;
            let count = &output[count_start..count_end];
            if !count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit()) {
                if let Ok(omitted) = count.parse::<u64>() {
                    let tail_start = count_end + PREVIEW_MARKER_SUFFIX.len();
                    let head = &output[..start];
                    let tail = &output[tail_start..];
                    let retained = (head.len() + tail.len()) as u64;
                    // Without an explicit original byte count (reasoning), only a
                    // centered marker can be ours. The odd byte goes to the tail and
                    // each end can lose up to three bytes at a UTF-8 boundary.
                    let centered = head.len() <= tail.len() + 3 && tail.len() <= head.len() + 4;
                    if let Some(original) = retained.checked_add(omitted) {
                        if declared_original.map_or(centered, |declared| original == declared) {
                            return Some((head, tail, original));
                        }
                    }
                }
            }
        }
        search = start + 1;
    }
    None
}

/// Render a UTF-8-safe head+tail preview no larger than `raw_budget` bytes from the retained
/// head and tail sources, reporting omitted bytes relative to `original_bytes`.
fn render_output_preview(
    head_source: &str,
    tail_source: &str,
    original_bytes: u64,
    raw_budget: usize,
) -> Option<String> {
    let marker_reserve = format!("\n... [truncated {original_bytes} bytes] ...\n");
    if raw_budget < marker_reserve.len() {
        return None;
    }
    let available = raw_budget - marker_reserve.len();
    let head_budget = available / 2;
    let tail_budget = available - head_budget;
    let mut head_end = head_budget.min(head_source.len());
    while head_end > 0 && !head_source.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let mut tail_start = tail_source.len().saturating_sub(tail_budget);
    while tail_start < tail_source.len() && !tail_source.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    if std::ptr::eq(head_source.as_ptr(), tail_source.as_ptr()) && head_end > tail_start {
        return None;
    }
    let retained = head_end + (tail_source.len() - tail_start);
    let omitted = original_bytes.saturating_sub(retained as u64);
    let preview = format!(
        "{}\n... [truncated {omitted} bytes] ...\n{}",
        &head_source[..head_end],
        &tail_source[tail_start..]
    );
    (preview.len() <= raw_budget).then_some(preview)
}

/// Truncate `text` to at most `limit` UTF-8 bytes, keeping a head and tail around an explicit
/// marker in the middle. The caller guarantees `text.len() > limit` and a sane limit.
fn truncate_head_tail(text: &str, limit: usize) -> String {
    // Reserve the widest marker this value can need; the actual omitted count has no more
    // digits, so the result can never exceed `limit`.
    let marker_reserve = format!("\n... [truncated {} bytes] ...\n", text.len());
    let available = limit.saturating_sub(marker_reserve.len());
    let head_budget = available / 2;
    let tail_budget = available - head_budget;
    let mut head_end = head_budget.min(text.len());
    while head_end > 0 && !text.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let mut tail_start = text.len().saturating_sub(tail_budget);
    while tail_start < text.len() && !text.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    if head_end > tail_start {
        // Only possible for an extremely small limit; fall back to a valid prefix.
        let mut end = limit.min(text.len());
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        return text[..end].to_owned();
    }
    let omitted = text.len() - head_end - (text.len() - tail_start);
    format!(
        "{}\n... [truncated {omitted} bytes] ...\n{}",
        &text[..head_end],
        &text[tail_start..]
    )
}
