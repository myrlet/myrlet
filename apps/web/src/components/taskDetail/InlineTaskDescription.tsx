/**
 * Lightweight, collapsible inline Task Instructions section (collapsed by default).
 *
 * Shows a single-line excerpt of the original instructions when collapsed,
 * expands inline as normal Markdown (never a code block, never truncated), and
 * keeps a quiet Copy action that always copies the exact original text.
 */

import { lazy, Suspense, useState } from "react";
import { ChevronRight, Copy } from "lucide-react";

const ResultMarkdown = lazy(() => import("../ResultMarkdown"));

export function InlineTaskDescription({
  prompt,
  onCopyText,
}: {
  readonly prompt: string;
  readonly onCopyText: (label: string, value: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const trimmed = prompt.trim();
  if (!trimmed) return null;

  const preview = trimmed
    .split(/\r?\n/)
    .map((line) => line.replace(/^#+\s*/, "").trim())
    .find((line) => line.length > 0) ?? trimmed;

  return (
    <details
      className="inline-task-desc"
      open={open}
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary className="inline-task-desc-summary">
        <ChevronRight size={13} className="inline-task-desc-chevron" aria-hidden="true" />
        <span className="inline-task-desc-title">Task instructions</span>
        <span className="inline-task-desc-preview">{preview}</span>
        <button
          type="button"
          className="inline-task-desc-copy"
          aria-label="Copy"
          title="Copy original task instructions"
          onClick={(event) => {
            event.preventDefault();
            event.stopPropagation();
            onCopyText("Task instructions", trimmed);
          }}
        >
          <Copy size={12} strokeWidth={1.75} aria-hidden="true" />
          <span>Copy</span>
        </button>
      </summary>
      {open ? (
        <div className="inline-task-desc-body">
          <Suspense fallback={<p className="inline-task-desc-fallback">{trimmed}</p>}>
            <ResultMarkdown markdown={trimmed} />
          </Suspense>
        </div>
      ) : null}
    </details>
  );
}
