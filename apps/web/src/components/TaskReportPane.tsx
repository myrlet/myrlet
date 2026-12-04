/**
 * Main-column report reader. The header and return control stay fixed while
 * the report body owns the only vertical scroll container.
 */

import { Suspense, lazy, useEffect, useRef } from "react";
import { ArrowLeft, Copy } from "lucide-react";

import { formatRelativeTime } from "../format";
import type { SnapshotTaskSummary, TaskRecord } from "../api/types";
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
  readonly tasks?: readonly SnapshotTaskSummary[];
  readonly onSelectTask?: (taskId: string) => void;
  /** The live selection, so an updated Result is shown without reopening. */
  readonly liveTask?: TaskRecord | null;
}

export function TaskReportPane({
  report,
  onClose,
  onCopyText,
  tasks = [],
  onSelectTask,
  liveTask = null,
}: TaskReportPaneProps) {
  const backRef = useRef<HTMLButtonElement | null>(null);
  const live = liveTask !== null && liveTask.id === report.taskId ? liveTask : null;
  const markdown =
    live !== null && live.resultMarkdown !== null ? live.resultMarkdown : report.markdown;
  const recordedAtMs =
    live !== null && live.resultMarkdown !== null
      ? live.resultRecordedAtMs
      : report.recordedAtMs;
  const title = live?.task.title || report.title;

  useEffect(() => {
    backRef.current?.focus();
  }, []);
  useEscapeLayer(true, onClose);

  return (
    <section className="task-report-pane" aria-label={`Report — ${title}`}>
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
          <h2>{title}</h2>
          {recordedAtMs === null ? null : (
            <span className="task-report-recorded">
              最后同步 {formatRelativeTime(recordedAtMs)}
            </span>
          )}
        </div>
        <span className="header-spacer" />
        <button
          type="button"
          className="button button-sm button-ghost"
          onClick={() => onCopyText("Report", markdown)}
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
          <Suspense fallback={<pre className="result-reader-fallback">{markdown}</pre>}>
            <ResultMarkdown markdown={markdown} />
          </Suspense>
        </div>
      </div>
    </section>
  );
}
