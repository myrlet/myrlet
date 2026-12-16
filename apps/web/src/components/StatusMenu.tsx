import { Check } from "lucide-react";

import type { TaskStatus } from "../api/types";
import { TASK_STATUSES, TASK_STATUS_META, formatCount } from "../format";
import { TaskStatusIcon } from "./StatusBadge";

/** Bar lengths compare the same loaded canvas population, even after selection. */
export function StatusMenu({
  statuses,
  counts,
  onToggle,
}: {
  readonly statuses: ReadonlySet<TaskStatus>;
  readonly counts: Readonly<Record<TaskStatus, number>>;
  readonly onToggle: (status: TaskStatus) => void;
}) {
  const largest = Math.max(1, ...TASK_STATUSES.map(status => counts[status]));
  return (
    <div className="filter-status" role="group" aria-label="Filter by status">
      {TASK_STATUSES.map(status => {
        const selected = statuses.has(status);
        const count = counts[status];
        const color = `var(--status-${status}-fg)`;
        return (
          <button key={status} type="button" className="filter-status-option"
            aria-pressed={selected} disabled={!count && !selected} onClick={() => onToggle(status)}>
            <span style={{ color }} aria-hidden><TaskStatusIcon status={status} size={16} /></span>
            <span>{TASK_STATUS_META[status].label}</span>
            <span className="filter-status-bar" aria-hidden>
              <span style={{ background: color, transform: `scaleX(${count / largest})` }} />
            </span>
            <span className="tabular">{formatCount(count)}</span>
            {selected && <Check size={14} className="filter-status-check" aria-hidden />}
          </button>
        );
      })}
    </div>
  );
}
