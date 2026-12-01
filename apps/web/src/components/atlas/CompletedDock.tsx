/**
 * Completed Dock: the collapsible archive of terminal Tasks.
 *
 * A Task reaches the dock only when it is terminal and no active Task still
 * relates to it (see `spatialLayout`). Clicking a row opens that Task in the
 * Inspector; the dock itself is presentation only.
 */

import { useMemo, useState } from "react";
import { CheckCircle2, ChevronUp, X, XCircle } from "lucide-react";

import type { SnapshotTaskSummary, TaskStatus } from "../../api/types";
import { TASK_STATUS_META, formatRelativeTime } from "../../format";

export interface CompletedDockProps {
  readonly archived: readonly SnapshotTaskSummary[];
  readonly selectedTaskId: string | null;
  readonly onSelectTask: (taskId: string) => void;
}

function DockStatus({ status }: { readonly status: TaskStatus }) {
  const meta = TASK_STATUS_META[status];
  const Icon = status === "finished" ? CheckCircle2 : XCircle;
  return (
    <span
      className="completed-dock-status"
      data-status={status}
      role="img"
      aria-label={`${meta.label} — ${meta.description}`}
      title={`${meta.label} — ${meta.description}`}
    >
      <Icon size={12} strokeWidth={1.75} aria-hidden="true" />
      <span>{meta.label}</span>
    </span>
  );
}

export function CompletedDock({ archived, selectedTaskId, onSelectTask }: CompletedDockProps) {
  const [open, setOpen] = useState(false);

  const counts = useMemo(() => {
    let finished = 0;
    let cancelled = 0;
    for (const task of archived) {
      if (task.status === "finished") finished += 1;
      else cancelled += 1;
    }
    return { finished, cancelled };
  }, [archived]);

  if (archived.length === 0) return null;

  return (
    <div className="completed-dock" data-open={open}>
      {open ? (
        <div className="completed-dock-tray" role="region" aria-label="Completed Tasks">
          <div className="completed-dock-tray-head">
            <span className="completed-dock-tray-title">Completed</span>
            <span className="header-spacer" />
            <button
              type="button"
              className="icon-button"
              aria-label="Close the Completed Dock"
              title="Close"
              onClick={() => setOpen(false)}
            >
              <X size={13} strokeWidth={1.75} aria-hidden="true" />
            </button>
          </div>
          <ul className="completed-dock-list">
            {archived.map((task) => (
              <li key={task.id}>
                <button
                  type="button"
                  className="completed-dock-row"
                  data-selected={task.id === selectedTaskId}
                  onClick={() => onSelectTask(task.id)}
                >
                  <span className="completed-dock-row-title truncate" title={task.title}>
                    {task.title || task.id}
                  </span>
                  <DockStatus status={task.status} />
                  <span className="completed-dock-row-time mono tabular">
                    {formatRelativeTime(task.finishedAtMs ?? task.updatedAtMs)}
                  </span>
                </button>
              </li>
            ))}
          </ul>
        </div>
      ) : null}
      <button
        type="button"
        className="completed-dock-pill"
        aria-expanded={open}
        aria-label={`Completed dock, ${counts.finished} ended, ${counts.cancelled} cancelled`}
        onClick={() => setOpen((current) => !current)}
      >
        <span className="completed-dock-pill-label">Completed</span>
        <span className="tabular">{counts.finished} ended</span>
        {counts.cancelled > 0 ? (
          <span className="tabular muted">{counts.cancelled} cancelled</span>
        ) : null}
        <ChevronUp
          size={13}
          strokeWidth={1.75}
          aria-hidden="true"
          className="completed-dock-chevron"
        />
      </button>
    </div>
  );
}
