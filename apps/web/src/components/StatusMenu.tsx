import { DropdownMenu, MenuCheckbox, MenuItem } from "../shared/ui/DropdownMenu";
import { Check, ChevronDown, SlidersHorizontal } from "lucide-react";

import type { TaskStatus } from "../api/types";

import { TASK_STATUSES, TASK_STATUS_META, formatCount } from "../format";
import { TaskStatusIcon } from "./StatusBadge";

export function StatusMenu({
  statuses,
  counts,
  onToggle,
  onClear,
}: {
  readonly statuses: ReadonlySet<TaskStatus>;
  readonly counts: Readonly<Record<TaskStatus, number>>;
  readonly onToggle: (status: TaskStatus) => void;
  readonly onClear: () => void;
}) {
  const label =
    statuses.size === 0
      ? "Status"
      : statuses.size === 1
        ? TASK_STATUS_META[[...statuses][0]].label
        : `${statuses.size} statuses`;

  return (
    <div className="filter-status">
      <DropdownMenu
        label="Filter by status"
        className="filter-status-menu"
        matchWidth
        trigger={
          <button type="button" className="filter-chip" data-active={statuses.size > 0}>
            <SlidersHorizontal size={12} aria-hidden />
            <span>{label}</span>
            <ChevronDown size={11} aria-hidden />
          </button>
        }
      >
        {TASK_STATUSES.map((status) => (
          <MenuCheckbox
            key={status}
            className="filter-status-option"
            checked={statuses.has(status)}
            disabled={!counts[status] && !statuses.has(status)}
            onCheckedChange={() => onToggle(status)}
            closeOnClick={false}
          >
            <span className="filter-status-check" aria-hidden>
              {statuses.has(status) && <Check size={12} />}
            </span>
            <span className="filter-status-icon" data-tone={status} aria-hidden>
              <TaskStatusIcon status={status} />
            </span>
            <span className="filter-status-label">{TASK_STATUS_META[status].label}</span>
            <span className="tabular muted">{formatCount(counts[status])}</span>
          </MenuCheckbox>
        ))}
        {!!statuses.size && (
          <MenuItem className="filter-status-clear" onClick={onClear}>
            Clear status filter
          </MenuItem>
        )}
      </DropdownMenu>
    </div>
  );
}
