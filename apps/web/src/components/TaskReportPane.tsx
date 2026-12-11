/**
 * Centered modal popup for reading a Task's Markdown Result.
 * Keeps the Canvas, List, and Task Panel intact underneath; Escape, backdrop
 * click, or the close button dismisses it cleanly.
 */

import { lazy, Suspense, useRef } from "react";
import { ArrowLeft, Copy, X } from "lucide-react";

import { formatRelativeTime } from "../format";
import type { TaskRecord } from "../api/types";
import { useEscapeLayer } from "../state/useEscapeLayer";
import { useModalFocus } from "../state/useModalFocus";

/** Keep the Markdown renderer out of the main bundle; open the report to load it. */
const ResultMarkdown = lazy(() => import("./ResultMarkdown"));

export interface TaskReportView {
  readonly source?: "summary";
  readonly taskId: string;
  readonly title: string;
  readonly markdown: string;
  readonly recordedAtMs: number | null;
  readonly scrollTop: number;
}

interface TaskReportPaneProps {
  readonly report: TaskReportView;
  readonly onClose: () => void;
  readonly onCopyText: (label: string, text: string) => void;
  /** The live selection, so an updated Result is shown without reopening. */
  readonly liveTask?: TaskRecord | null;
}

export function TaskReportPane({
  report,
  onClose,
  onCopyText,
  liveTask = null,
}: TaskReportPaneProps) {
  const closeRef = useRef<HTMLButtonElement | null>(null);
  const { panelRef, onKeyDown: onDialogKeyDown } = useModalFocus<HTMLElement>({
    open: true,
    initialFocusRef: closeRef,
  });
  const live = liveTask !== null && liveTask.id === report.taskId ? liveTask : null;
  const liveResult = live?.deliverable.result ?? null;
  const summary = report.source === "summary";
  const markdown = live ? (summary ? live.deliverable.summary : liveResult?.markdown) ?? "" : report.markdown;
  const recordedAtMs = summary ? null : liveResult?.recordedAtMs ?? report.recordedAtMs;
  const title = live?.task.title || report.title;

  useEscapeLayer(true, onClose);

  return (
    <div
      className="task-report-backdrop"
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <section
        ref={panelRef}
        className="task-report-pane"
        role="dialog"
        aria-modal="true"
        aria-label={`${summary ? "Harness summary" : "Result report"} — ${title}`}
        tabIndex={-1}
        onKeyDown={onDialogKeyDown}
      >
        <header className="task-report-header">
          <button
            type="button"
            className="button button-sm button-ghost task-report-back"
            onClick={onClose}
          >
            <ArrowLeft size={13} strokeWidth={1.75} aria-hidden="true" />
            <span>Back to task</span>
          </button>
          <div className="task-report-heading">
            <h2 title={title}>{title}</h2>
            {recordedAtMs === null ? null : (
              <span className="task-report-recorded">
                Result recorded {formatRelativeTime(recordedAtMs)}
              </span>
            )}
          </div>
          <span className="header-spacer" />
          <button
            type="button"
            className="button button-sm button-ghost"
            onClick={() => onCopyText(summary ? "Harness summary" : "Full result", markdown)}
          >
            <Copy size={13} strokeWidth={1.75} aria-hidden="true" />
            <span>{summary ? "Copy summary" : "Copy result"}</span>
          </button>
          <button
            ref={closeRef}
            type="button"
            className="icon-button"
            aria-label="Close result dialog"
            title="Close (Esc)"
            onClick={onClose}
          >
            <X size={16} strokeWidth={1.75} aria-hidden="true" />
          </button>
        </header>
        <div className="task-report-scroll">
          <Suspense
            fallback={<p className="task-report-loading">Loading result…</p>}
          >
            {summary ? <p className="ra-summary-text" data-expanded="true">{markdown}</p> : <ResultMarkdown markdown={markdown} />}
          </Suspense>
        </div>
      </section>
    </div>
  );
}
