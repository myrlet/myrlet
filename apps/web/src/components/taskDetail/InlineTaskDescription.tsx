/**
 * Inline Task Instructions section.
 *
 * The instructions body stays visible, clamped to three lines, so the Overview
 * keeps showing what the Task actually asks without dominating the column.
 * Expanding renders the exact text as HTML-disabled Markdown; Copy always
 * copies the original string, never the rendered form.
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

  return (
    <section
      className="inline-task-desc"
      data-expanded={open ? "true" : undefined}
      aria-label="Task instructions"
    >
      <div className="inline-task-desc-head">
        <button
          type="button"
          className="inline-task-desc-toggle"
          aria-expanded={open}
          title={open ? "Collapse instructions" : "Expand instructions"}
          onClick={() => setOpen((current) => !current)}
        >
          <ChevronRight size={13} className="inline-task-desc-chevron" aria-hidden="true" />
          <span className="inline-task-desc-title">Task instructions</span>
        </button>
        <button
          type="button"
          className="inline-task-desc-copy"
          aria-label="Copy"
          title="Copy original task instructions"
          onClick={() => onCopyText("Task instructions", trimmed)}
        >
          <Copy size={12} strokeWidth={1.75} aria-hidden="true" />
          <span>Copy</span>
        </button>
      </div>
      {open ? (
        <div className="inline-task-desc-body">
          <Suspense fallback={<p className="inline-task-desc-fallback">{trimmed}</p>}>
            <ResultMarkdown markdown={trimmed} />
          </Suspense>
        </div>
      ) : (
        <p className="inline-task-desc-clamp">{trimmed}</p>
      )}
    </section>
  );
}
