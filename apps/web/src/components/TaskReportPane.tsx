/**
 * Centered modal popup for reading a Task's Markdown Result.
 * Keeps the Canvas, List, and Task Panel intact underneath; Escape, backdrop
 * click, or the close button dismisses it cleanly.
 */

import { Suspense, lazy, useEffect, useRef } from "react";
import { Copy, X } from "lucide-react";

import { formatRelativeTime } from "../format";
import type { TaskRecord } from "../api/types";
import { useEscapeLayer } from "../state/useEscapeLayer";

const ResultMarkdown = lazy(() => import("./ResultMarkdown"));

export interface TaskReportView {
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
  const live = liveTask !== null && liveTask.id === report.taskId ? liveTask : null;
  const markdown =
    live !== null && live.resultMarkdown !== null ? live.resultMarkdown : report.markdown;
  const recordedAtMs =
    live !== null && live.resultMarkdown !== null
      ? live.resultRecordedAtMs
      : report.recordedAtMs;
  const title = live?.task.title || report.title;

  useEffect(() => {
    closeRef.current?.focus();
  }, []);
  useEscapeLayer(true, onClose);

  return (
    <div
      className="task-report-backdrop"
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <section
        className="task-report-pane"
        role="dialog"
        aria-modal="true"
        aria-label={`结果报告 — ${title}`}
      >
        <header className="task-report-header">
          <div className="task-report-heading">
            <h2 title={title}>{title}</h2>
            {recordedAtMs === null ? null : (
              <span className="task-report-recorded">
                结果记录于 {formatRelativeTime(recordedAtMs)}
              </span>
            )}
          </div>
          <span className="header-spacer" />
          <button
            type="button"
            className="button button-sm button-ghost"
            onClick={() => onCopyText("结果全文", markdown)}
          >
            <Copy size={13} strokeWidth={1.75} aria-hidden="true" />
            <span>复制结果</span>
          </button>
          <button
            ref={closeRef}
            type="button"
            className="icon-button"
            aria-label="关闭结果弹窗"
            title="关闭 (Esc)"
            onClick={onClose}
          >
            <X size={16} strokeWidth={1.75} aria-hidden="true" />
          </button>
        </header>
        <div className="task-report-scroll">
          <Suspense fallback={<pre className="result-reader-fallback">{markdown}</pre>}>
            <ResultMarkdown markdown={markdown} />
          </Suspense>
        </div>
      </section>
    </div>
  );
}
