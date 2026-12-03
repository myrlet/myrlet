/**
 * One visible outline row: hierarchy + title + relationship pills, the honest
 * status icon, the latest Progress summary, the claiming Worker line, the
 * scope's workspace and last-write age, and the desktop-only Copy ID action.
 *
 * Presentation only: the row reads a projected `TreeRow` and the live Worker
 * map, and reports selection, expansion, and copy through callbacks. Fact
 * honesty: five Hub states only (`已结束`, never a verdict), worker
 * online/offline indicators read strictly from live Worker records, and empty
 * progress/worker cells render nothing rather than an em-dash placeholder.
 * The Worker cell is a dot plus its name; the executor kind and slot stay in
 * the hover title so the cell never states a derived kind as a second fact.
 */

import type { CSSProperties, KeyboardEvent } from "react";
import { ChevronRight, Copy, GitBranch, RotateCcw } from "lucide-react";

import type { WorkerRecord } from "../../api/types";
import {
  CANCEL_STATE_LABELS,
  EXECUTOR_KIND_LABELS,
  TASK_STATUS_META,
  formatCount,
  formatProgressCounts,
  formatRelativeTime,
  formatStaleEstimate,
} from "../../format";
import { shortId } from "../../model/shortId";
import { descendantUnfinishedCount } from "../../model/subtree";
import { taskProgressSummary } from "../../model/taskIndex";
import type { TreeRow } from "../../model/taskTree";
import type { TaskWorkContext } from "../../model/taskContext";
import { isWorkerOnline, workerLabel } from "../../model/workerPresence";
import { ProgressMeter } from "../ProgressMeter";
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
  /** All Tasks scope: render the Task's workspace. */
  readonly showWorkspace?: boolean;
  /** Drop the UPDATED cell when the Inspector narrows the List. */
  readonly showUpdated?: boolean;
  readonly taskContext?: TaskWorkContext | null;
  readonly containsSelection?: boolean;
}

/** Workspace regardless of whether the source is a summary or full record. */
function rowWorkspace(row: TreeRow): string {
  return "task" in row.task ? row.task.task.workspaceId : row.task.workspaceId;
}

function rowSubtree(row: TreeRow) {
  return row.task.subtree;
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
    showWorkspace = false,
    showUpdated = true,
    taskContext = null,
    containsSelection = false,
  } = props;

  const claimedWorkerId = row.task.claimedWorkerId;
  const progress = taskProgressSummary(row.task);
  const workerRecord = claimedWorkerId ? workerById.get(claimedWorkerId) : undefined;
  const online = isWorkerOnline(workerRecord);
  const subtree = rowSubtree(row);
  const unfinishedChildren = descendantUnfinishedCount(subtree, row.status);
  const visibleContext =
    taskContext?.kind === "parent" && row.depth > 0 ? null : taskContext;
  const childPresenceContext =
    visibleContext === null &&
    row.depth > 0 &&
    row.status === "dispatched" &&
    claimedWorkerId !== null &&
    workerRecord !== undefined &&
    !online
      ? `Worker ${workerLabel(workerRecord)} 离线`
      : null;
  const executorKindLabel =
    row.task.executorKind !== null ? EXECUTOR_KIND_LABELS[row.task.executorKind] : null;
  const terminal = TASK_STATUS_META[row.status].terminal;
  /* A terminal Task keeps only the counts its Harness last reported; its
     estimate is not a live fact and must not be rendered as one. */
  const estimate =
    progress === null || terminal
      ? null
      : formatStaleEstimate(progress.estimatedRemainingMs, row.task.updatedAtMs, online);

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
      data-status={row.status}
      data-depth={row.depth}
      style={{ "--list-depth": row.depth } as CSSProperties}
      data-root={row.depth === 0}
      data-selected={selected}
      data-match={row.matchesFilter}
      aria-selected={selected}
      tabIndex={0}
      onClick={(event) => {
        event.currentTarget.focus();
        onSelectTask(row.id);
      }}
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

        <span className="list-task-main">
          <span className="list-task-title" title={`${row.title} (${row.id})`}>
            {row.title}
          </span>
          {visibleContext === null && childPresenceContext === null ? null : (
            <span
              className="list-task-context"
              data-kind={visibleContext?.kind ?? "worker"}
              title={
                visibleContext === null
                  ? childPresenceContext ?? undefined
                  : [visibleContext.text, visibleContext.detail].filter(Boolean).join(" · ")
              }
            >
              <span>{visibleContext?.text ?? childPresenceContext}</span>
              {visibleContext?.detail == null ? null : (
                <span className="list-task-context-detail"> · {visibleContext.detail}</span>
              )}
            </span>
          )}
        </span>

        {row.hasChildren ? (
          <span
            className="list-micro-pill"
            data-child-summary="true"
            title={`${formatCount(row.childCount)} child Tasks; ${formatCount(
              unfinishedChildren,
            )} unfinished`}
          >
            {row.childCount} 子任务
            {unfinishedChildren === 0 ? "" : ` · ${unfinishedChildren} 未结束`}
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
          {containsSelection ? (
            <span className="list-micro-pill" data-current-child="true">
              包含当前任务
            </span>
          ) : null}
      </div>

      {/* 2. Honest V1 status icon (Chinese name in its accessible label and
          title), plus the cancellation answer when one is recorded: `cancelled`
          alone never proves the process stopped. */}
      <div role="cell" className="list-cell list-cell-status">
        <TaskStatusBadge status={row.status} variant="icon" />
        {row.status === "cancelled" && row.task.cancelState !== null ? (
          <span
            className="list-cancel-state"
            title={CANCEL_STATE_LABELS[row.task.cancelState]}
          >
            {CANCEL_STATE_LABELS[row.task.cancelState]}
          </span>
        ) : null}
      </div>

      {/* 3. Latest Progress summary only; no dash placeholder when absent. On
          phones a row drops this line unless the Harness actually reported
          Progress. An active Task keeps its counts and meter on one line, with
          the Harness's own estimate — if any — on a second line. A terminal
          Task keeps only the final recorded counts as static text: no meter,
          percentage, or estimate, because nothing is still moving. */}
      <div
        role="cell"
        className="list-cell list-cell-progress"
        data-empty={progress === null}
        data-progress={progress ? "reported" : claimedWorkerId ? "none" : "unassigned"}
      >
        {progress === null ? (
          claimedWorkerId ? (
            <span className="list-progress-muted" title="No Progress reported for this claim">
              No progress
            </span>
          ) : null
        ) : terminal ? (
          <span className="list-progress-line">
            <span
              className="list-progress-text tabular"
              title={`Final recorded Progress: ${formatProgressCounts(progress)} steps`}
            >
              {formatProgressCounts(progress)}
            </span>
          </span>
        ) : (
          <>
            <span className="list-progress-line">
              <span
                className="list-progress-text tabular"
                title={`Latest Progress: ${formatProgressCounts(progress)} steps`}
              >
                {formatProgressCounts(progress)}
              </span>
              <ProgressMeter
                summary={progress}
                label="Latest Progress"
                className="list-progress-meter"
              />
            </span>
            {estimate === null ? null : (
              <span
                className="list-progress-age mono"
                data-stale={estimate.stale ? "true" : undefined}
                title={
                  estimate.stale
                    ? "Harness estimate is stale; the text includes its last report time"
                    : "Harness estimate of remaining Task time"
                }
              >
                {estimate.text}
              </span>
            )}
          </>
        )}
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

      {/* 5. Workspace, only in the All Tasks scope: the one fact that changes
          between roots there. Empty never renders a placeholder. */}
      {showWorkspace ? (
        <div role="cell" className="list-cell list-cell-workspace">
          <span className="list-workspace-text truncate" title={rowWorkspace(row)}>
            {rowWorkspace(row)}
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
