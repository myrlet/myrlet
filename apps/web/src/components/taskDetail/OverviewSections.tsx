/**
 * Overview clamped, collapsible sections: the Harness Summary (Markdown, shown
 * only without a Result) and the Prompt.
 *
 * Both start collapsed; expanding is a local reading choice and never changes
 * what the Hub recorded.
 */

import { useState } from "react";
import { ChevronDown, Copy } from "lucide-react";

import ResultMarkdown from "../ResultMarkdown";

/* --------------------------------------------------------------------- */
/* 3. Harness summary                                                     */
/* --------------------------------------------------------------------- */

export function HarnessSummary({
  summary,
  onCopyText,
}: {
  readonly summary: string;
  readonly onCopyText: (label: string, text: string) => void;
}) {
  const [open, setOpen] = useState(false);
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
      <div className="summary-box" data-clamp={open ? undefined : "true"}>
        <ResultMarkdown markdown={summary} />
      </div>
      <button
        type="button"
        className="overview-more"
        aria-expanded={open}
        onClick={() => setOpen((current) => !current)}
      >
        {open ? "Collapse" : "Expand"}
        <ChevronDown
          size={12}
          strokeWidth={1.75}
          aria-hidden="true"
          className="overview-more-chevron"
          data-open={open ? "true" : "false"}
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
  const [open, setOpen] = useState(false);
  return (
    <section className="detail-section overview-prompt" aria-label="Prompt">
      <div className="prompt-box-head">
        <h3 className="detail-section-title">Prompt</h3>
        <span className="header-spacer" />
        <button
          type="button"
          className="button button-sm button-ghost"
          onClick={() => onCopyText("Prompt", prompt)}
          title="Copy Prompt"
        >
          <Copy size={12} strokeWidth={1.75} aria-hidden="true" />
          <span>Copy</span>
        </button>
      </div>
      <div className="prompt-box prompt-box-clamp" data-clamp={open ? undefined : "true"}>
        <pre className="prompt-box-text">{prompt}</pre>
      </div>
      <button
        type="button"
        className="overview-more"
        aria-expanded={open}
        onClick={() => setOpen((current) => !current)}
      >
        {open ? "Less" : "More"}
        <ChevronDown
          size={12}
          strokeWidth={1.75}
          aria-hidden="true"
          className="overview-more-chevron"
          data-open={open ? "true" : "false"}
        />
      </button>
    </section>
  );
}
