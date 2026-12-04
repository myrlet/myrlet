/**
 * Collapsible inline Task Description section (collapsed by default).
 * Preserves full prompt content with Copy functionality inside the Unified Task Panel.
 */

import { ChevronRight, Copy } from "lucide-react";

export function InlineTaskDescription({
  prompt,
  onCopyText,
}: {
  readonly prompt: string;
  readonly onCopyText: (label: string, value: string) => void;
}) {
  const trimmed = prompt.trim();
  if (!trimmed) return null;
  const preview = trimmed.split(/\r?\n/)[0] ?? trimmed;

  return (
    <details className="inline-task-desc">
      <summary className="inline-task-desc-summary">
        <ChevronRight size={13} className="inline-task-desc-chevron" aria-hidden="true" />
        <span className="inline-task-desc-title">任务说明</span>
        <span className="inline-task-desc-preview">{preview}</span>
      </summary>
      <div className="inline-task-desc-body">
        <div className="inline-task-desc-actions">
          <button
            type="button"
            className="button button-sm button-ghost"
            onClick={() => onCopyText("任务说明", trimmed)}
          >
            <Copy size={12} strokeWidth={1.75} aria-hidden="true" />
            <span>复制</span>
          </button>
        </div>
        <pre className="inline-task-desc-text" tabIndex={0}>
          {trimmed}
        </pre>
      </div>
    </details>
  );
}
