/**
 * Overview clamped, collapsible sections: the Harness Summary (Markdown, shown
 * only without a Result) and the Prompt.
 *
 * Both start collapsed; expanding is a local reading choice and never changes
 * what the Hub recorded.
 */

import { ChevronDown, Copy } from "lucide-react";

import ResultMarkdown from "../ResultMarkdown";

/* --------------------------------------------------------------------- */
/* 3. Harness summary                                                     */
/* --------------------------------------------------------------------- */

export function HarnessSummary({
  summary,
  onCopyText,
  onOpenReport,
}: {
  readonly summary: string;
  readonly onCopyText: (label: string, text: string) => void;
  readonly onOpenReport: () => void;
}) {
  return (
    <section className="detail-section overview-summary" aria-label="Harness Summary">
      <div className="prompt-box-head">
        <h3 className="detail-section-title">Harness Summary</h3>
        <span className="header-spacer" />
        <button
          type="button"
          className="button button-sm button-ghost"
          onClick={() => onCopyText("Harness summary", summary)}
          title="Copy the Harness summary"
        >
          <Copy size={12} strokeWidth={1.75} aria-hidden="true" />
          <span>Copy</span>
        </button>
      </div>
      <div className="summary-box" data-clamp="true">
        <ResultMarkdown markdown={summary} />
      </div>
      <button
        type="button"
        className="overview-more"
        data-report-trigger="true"
        onClick={onOpenReport}
      >
        阅读全文
        <ChevronDown
          size={12}
          strokeWidth={1.75}
          aria-hidden="true"
          className="overview-more-chevron"
          data-open="true"
        />
      </button>
    </section>
  );
}


export function PromptSection({
  prompt,
  onCopyText,
}: {
  readonly prompt: string;
  readonly onCopyText: (label: string, text: string) => void;
}) {
  if (!prompt.trim()) return null;
  return (
    <section className="overview-prompt" aria-label="Prompt">
      <details className="overview-prompt-disclosure">
        <summary className="overview-prompt-summary">
          <span>任务说明</span>
          <span className="header-spacer" />
          <button
            type="button"
            className="icon-button"
            onClick={(event) => {
              event.preventDefault();
              event.stopPropagation();
              onCopyText("Prompt", prompt);
            }}
            aria-label="复制任务说明"
            title="复制任务说明"
          >
            <Copy size={13} />
          </button>
        </summary>
        <p className="brief-prompt-text">{prompt}</p>
      </details>
    </section>
  );
}
