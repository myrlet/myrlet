/**
 * One visible outline row: hierarchy + title + relationship pills, the honest
 * status badge, the latest Progress summary, the claiming Worker line, the
 * scope's category and last-write age, and the desktop-only Copy ID action.
 *
 * Presentation only: the row reads a projected `TreeRow` and the live Worker
 * map, and reports selection, expansion, and copy through callbacks. Fact
 * honesty: five Hub states only (`Handling ended`, never a verdict), worker
 * online/offline indicators read strictly from live Worker records, and empty
 * progress/worker cells render nothing rather than an em-dash placeholder.
 * The Worker cell is a dot plus its name; the executor kind and slot stay in
 * the hover title so the cell never states a derived kind as a second fact.
 */

import type { CSSProperties, KeyboardEvent } from "react";
import { ChevronRight, Copy, GitBranch, RotateCcw } from "lucide-react";

import type { WorkerRecord } from "../../api/types";
import { EXECUTOR_KIND_LABELS, formatCount, formatEstimate, formatProgressCounts, formatRelativeTime } from "../../format";
import { shortId } from "../../model/shortId";
import { taskProgressSummary } from "../../model/taskIndex";
import type { TreeRow } from "../../model/taskTree";
import { isWorkerOnline, workerLabel } from "../../model/workerPresence";
import { TaskStatusBadge } from "../StatusBadge";
import { TreeConnectors } from "./TreeConnectors";

export interface OutlineRowProps {
  readonly row: TreeRow;
  readonly selected: boolean;
  readonly workerById: ReadonlyMap<string, WorkerRecord>;
  readonly onSelectTask: (taskId: string) => void;
  readonly onToggleExpand: (taskId: string) => void;
  readonly onCopyId: (taskId: string) => void;
  /** Phone layout: the row has no copy action at all. */
  readonly compact: boolean;
  /** All Tasks scope: render the Task's category. */
  readonly showCategory?: boolean;
  /** Drop the UPDATED cell when the Inspector narrows the List. */
  readonly showUpdated?: boolean;
}

/** Category regardless of whether the source is a summary or full record. */
function rowCategory(row: TreeRow): string {
  return "task" in row.task ? row.task.task.category : row.task.category;
}

export function OutlineRow(props: OutlineRowProps) {
  const {
    row,
    selected,
    workerById,
    onSelectTask,
    onToggleExpand,
    onCopyId,
    compact,
    showCategory = false,
    showUpdated = true,
  } = props;

  const claimedWorkerId = row.task.claimedWorkerId;
  const progress = taskProgressSummary(row.task);
  const workerRecord = claimedWorkerId ? workerById.get(claimedWorkerId) : undefined;
  const online = isWorkerOnline(workerRecord);
  const executorKindLabel =
    row.task.executorKind !== null ? EXECUTOR_KIND_LABELS[row.task.executorKind] : null;

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>): void => {
    if (event.target !== event.currentTarget) {
      return;
    }
    switch (event.key) {
      case "Enter":
      case " ":
        event.preventDefault();
        onSelectTask(row.id);
        break;
      /* Left / Right expand or collapse this row's own branch. Only a row that
         owns children has one; vertical movement belongs to the workspace. */
      case "ArrowRight":
        if (row.hasChildren && !row.expanded) {
          event.preventDefault();
          onToggleExpand(row.id);
        }
        break;
      case "ArrowLeft":
        if (row.hasChildren && row.expanded) {
          event.preventDefault();
          onToggleExpand(row.id);
        }
        break;
      default:
        break;
    }
  };

  return (
    <div
      role="row"
      className="list-row"
      data-task-id={row.id}
      data-depth={row.depth}
      style={{ "--list-depth": row.depth } as CSSProperties}
      data-root={row.depth === 0}
      data-selected={selected}
      data-match={row.matchesFilter}
      aria-selected={selected}
      tabIndex={0}
      onClick={() => onSelectTask(row.id)}
      onKeyDown={handleKeyDown}
    >
      {/* 1. Hierarchy + primary title + relationship badges */}
      <div role="cell" className="list-cell list-cell-task">
        <TreeConnectors
          depth={row.depth}
          isLastSibling={row.isLastSibling}
          continuations={row.ancestorContinuations}
        />

        {row.hasChildren ? (
          <button
            type="button"
            className="tree-toggle"
            data-expanded={row.expanded}
            aria-expanded={row.expanded}
            aria-label={`${row.expanded ? "Collapse" : "Expand"} ${row.title} — ${
              row.childCount === 1 ? "1 child Task" : `${formatCount(row.childCount)} child Tasks`
            }`}
            onClick={(event) => {
              event.stopPropagation();
              onToggleExpand(row.id);
            }}
          >
            <ChevronRight size={13} aria-hidden="true" />
          </button>
        ) : (
          <span className="list-leaf-marker" aria-hidden="true" />
        )}

        <span className="list-task-title" title={`${row.title} (${row.id})`}>
          {row.title}
        </span>

        {row.hasChildren && !row.expanded ? (
          <span
            className="list-micro-pill"
            title={`${formatCount(row.childCount)} collapsed child Tasks`}
          >
            +{formatCount(row.childCount)}
          </span>
        ) : null}
        {row.dependencyCount > 0 ? (
          <span
            className="list-micro-pill"
            title={`${formatCount(row.dependencyCount)} sibling ${
              row.dependencyCount === 1 ? "dependency" : "dependencies"
            }`}
          >
            <GitBranch size={10} aria-hidden="true" />
            <span>{row.dependencyCount === 1 ? "dep" : `${row.dependencyCount} deps`}</span>
          </span>
        ) : null}
        {row.hasSourceTask ? (
          <span className="list-micro-pill" title="Created from a source Task (copy / retry)">
            <RotateCcw size={10} aria-hidden="true" />
            <span>retry</span>
          </span>
        ) : null}
      </div>

      {/* 2. Honest V1 status badge */}
      <div role="cell" className="list-cell list-cell-status">
        <TaskStatusBadge status={row.status} />
      </div>

      {/* 3. Latest Progress summary only; no dash placeholder when absent. On
          phones a row drops this line unless the Harness actually reported
          Progress. An accepted empty plan stays visible as `0/0` with no
          percentage, and an unreported estimate stays a dash. */}
      <div
        role="cell"
        className="list-cell list-cell-progress"
        data-empty={progress === null}
        data-progress={progress ? "reported" : claimedWorkerId ? "none" : "unassigned"}
      >
        {progress ? (
          <span className="list-progress-line">
            <span className="list-progress-text tabular">
              {formatProgressCounts(progress)}
              {progress.percentage === null ? null : (
                <span className="list-progress-percent"> · {progress.percentage}%</span>
              )}
            </span>
            <span
              className="list-progress-age mono"
              title="Harness estimate of remaining Task time, as reported"
            >
              {formatEstimate(progress.estimatedRemainingMs)}
            </span>
          </span>
        ) : claimedWorkerId ? (
          <span className="list-progress-muted" title="No Progress reported for this claim">
            No progress
          </span>
        ) : null}
      </div>

      {/* 4. Worker dot + name only; executor kind and slot stay in the title. */}
      <div
        role="cell"
        className="list-cell list-cell-worker"
        data-empty={claimedWorkerId === null}
      >
        {claimedWorkerId ? (
          <span
            className="list-worker-chip"
            title={`${
              workerRecord ? workerLabel(workerRecord) : claimedWorkerId
            } (${online ? "online" : "offline"}) · slot ${row.task.slotId ?? "—"}${
              executorKindLabel ? ` · ${executorKindLabel}` : ""
            }`}
          >
            <span
              className="connection-dot"
              data-state={online ? "online" : "offline"}
              aria-hidden="true"
            />
            <span className="list-worker-id mono truncate">
              {workerRecord ? workerLabel(workerRecord) : shortId(claimedWorkerId)}
            </span>
          </span>
        ) : null}
      </div>

      {/* 5. Category, only in the All Tasks scope: the one fact that changes
          between roots there. Empty never renders a placeholder. */}
      {showCategory ? (
        <div role="cell" className="list-cell list-cell-category">
          <span className="list-category-text truncate" title={rowCategory(row)}>
            {rowCategory(row)}
          </span>
        </div>
      ) : null}

      {/* 6. Last Hub write, the same relative wording the Inspector uses. */}
      {showUpdated ? (
        <div role="cell" className="list-cell list-cell-updated">
          <span className="list-updated-text mono" title="Last Hub write">
            {formatRelativeTime(row.task.updatedAtMs)}
          </span>
        </div>
      ) : null}

      {/* 7. Desktop-only copy ID; mobile keeps copying in Task Detail. */}
      {compact ? null : (
        <div role="cell" className="list-cell list-cell-actions">
          <div className="list-row-actions">
            <button
              type="button"
              className="list-action-btn"
              title="Copy Task ID"
              aria-label={`Copy Task ID ${row.id}`}
              onClick={(event) => {
                event.stopPropagation();
                onCopyId(row.id);
              }}
            >
              <Copy size={12} aria-hidden="true" />
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
