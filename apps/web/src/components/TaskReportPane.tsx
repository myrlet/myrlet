/**
 * Main-column report reader. The header and return control stay fixed while
 * the report body owns the only vertical scroll container.
 */

import { Suspense, lazy, useEffect, useRef } from "react";
import { ArrowLeft, Copy } from "lucide-react";

import { formatRelativeTime } from "../format";
import type { SnapshotTaskSummary } from "../api/types";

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
  readonly tasks?: readonly SnapshotTaskSummary[];
  readonly onSelectTask?: (taskId: string) => void;
}

export function TaskReportPane({
  report,
  onClose,
  onCopyText,
  tasks = [],
  onSelectTask,
}: TaskReportPaneProps) {
  const backRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    backRef.current?.focus();
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      onClose();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [onClose]);

  return (
    <section className="task-report-pane" aria-label={`Report — ${report.title}`}>
      <header className="task-report-header">
        <button
          ref={backRef}
          type="button"
          className="button button-sm button-ghost task-report-back"
          onClick={onClose}
        >
          <ArrowLeft size={13} strokeWidth={1.75} aria-hidden="true" />
          <span>返回任务</span>
        </button>
        <div className="task-report-heading">
          <span className="workspace-context-kicker">REPORT</span>
          <h2>{report.title}</h2>
          {report.recordedAtMs === null ? null : (
            <span className="task-report-recorded">
              最后同步 {formatRelativeTime(report.recordedAtMs)}
            </span>
          )}
        </div>
        <span className="header-spacer" />
        <button
          type="button"
          className="button button-sm button-ghost"
          onClick={() => onCopyText("Report", report.markdown)}
        >
          <Copy size={12} strokeWidth={1.75} aria-hidden="true" />
          <span>复制全文</span>
        </button>
      </header>
      <div className="task-report-layout">
        <nav className="task-report-index" aria-label="Task index">
          {tasks.map((task) => (
            <button
              key={task.id}
              type="button"
              data-active={task.id === report.taskId}
              onClick={() => onSelectTask?.(task.id)}
            >
              <span>{task.title || task.id}</span>
              <span>{task.status}</span>
            </button>
          ))}
        </nav>
        <div className="task-report-scroll">
          <Suspense fallback={<pre className="result-reader-fallback">{report.markdown}</pre>}>
            <ResultMarkdown markdown={report.markdown} />
          </Suspense>
        </div>
      </div>
    </section>
  );
}
