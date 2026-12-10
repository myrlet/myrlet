/**
 * Compact hover peek card for a Task on the Board or List.
 *
 * Renders strictly from the loaded `SnapshotTaskSummary` and `WorkerRecord[]`
 * with zero background network fetches on hover. Clicking "Open task" opens
 * the full Task Detail workbench.
 */

import { ArrowUpRight, Clock3, Cpu, Layers, MessageSquare } from "lucide-react";

import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary } from "../api/types";
import {
  CANCEL_STATE_LABELS,
  TASK_STATUS_META,
  formatProgressCounts,
  formatRelativeTime,
} from "../format";
import { shortId } from "../model/shortId";
import { isWorkerOnline, workerLabel } from "../model/workerPresence";
import type { TaskDetailPanelProps } from "./TaskDetailPanel";
import { TaskStatusBadge } from "./StatusBadge";
import { HarnessGlyph, harnessName } from "./workers/WorkerInventory";

export type HoverTaskDetailProps = Omit<
  TaskDetailPanelProps,
  | "selectedTaskId"
  | "task"
  | "tree"
  | "loading"
  | "error"
  | "onRetry"
  | "onDismissError"
  | "summary"
> & {
  readonly summary: SnapshotTaskSummary;
  readonly onAuthFailure: (client: HubClient) => void;
};

export function HoverTaskDetail({
  summary,
  workers = [],
  workerOnline,
  onClose,
  onToggleExpanded,
  onSelectTask,
}: HoverTaskDetailProps) {
  const worker =
    summary.claimedWorkerId === null
      ? null
      : (workers.find((item) => item.workerId === summary.claimedWorkerId) ?? null);
  const online =
    summary.claimedWorkerId === null
      ? undefined
      : (workerOnline?.get(summary.claimedWorkerId) ??
        (worker === null ? undefined : isWorkerOnline(worker)));
  const progress =
    summary.progressSummary !== null ? formatProgressCounts(summary.progressSummary) : null;
  const blockedCount = summary.blockedBy.length;
  const openFullTask = (): void => {
    onClose();
    if (onToggleExpanded) {
      onToggleExpanded();
    } else {
      onSelectTask(summary.id);
    }
  };

  const stateHint =
    summary.status === "held" && blockedCount > 0
      ? `Blocked by ${blockedCount} ${blockedCount === 1 ? "prerequisite" : "prerequisites"}`
      : summary.status === "draft"
        ? "Not released for execution"
        : summary.status === "cancelled"
          ? summary.cancelState
            ? CANCEL_STATE_LABELS[summary.cancelState]
            : "Cancellation answer not recorded"
          : summary.status === "queued"
            ? "Waiting for a Worker to claim"
            : summary.status === "dispatched" && online === false
              ? "Worker offline · last observed"
              : TASK_STATUS_META[summary.status].description;

  return (
    <div className="task-peek-card" data-status={summary.status}>
      <div className="task-peek-head">
        <TaskStatusBadge status={summary.status} compact />
        {summary.spaceId ? <span className="task-peek-space">{summary.spaceId}</span> : null}
        <span className="task-peek-id mono">{shortId(summary.id)}</span>
      </div>

      <h3 className="task-peek-title">{summary.title || summary.id}</h3>
      <p className="task-peek-hint">{stateHint}</p>

      <dl className="task-peek-facts">
        {summary.claimedWorkerId !== null ? (
          <div className="task-peek-fact">
            <dt>
              <Cpu size={11} aria-hidden="true" />
              <span>Worker</span>
            </dt>
            <dd>
              <span>{worker ? workerLabel(worker) : shortId(summary.claimedWorkerId)}</span>
              {summary.executorKind ? (
                <span className="task-peek-harness">
                  <HarnessGlyph kind={summary.executorKind} />
                  <span>{harnessName(summary.executorKind)}</span>
                </span>
              ) : null}
            </dd>
          </div>
        ) : null}

        {progress !== null ? (
          <div className="task-peek-fact">
            <dt>
              <Layers size={11} aria-hidden="true" />
              <span>Progress</span>
            </dt>
            <dd className="tabular">{progress} steps</dd>
          </div>
        ) : null}

        <div className="task-peek-fact">
          <dt>
            <MessageSquare size={11} aria-hidden="true" />
            <span>Activity</span>
          </dt>
          <dd className="tabular">
            {summary.activityCount} {summary.activityCount === 1 ? "event" : "events"}
          </dd>
        </div>

        <div className="task-peek-fact">
          <dt>
            <Clock3 size={11} aria-hidden="true" />
            <span>Updated</span>
          </dt>
          <dd className="tabular">{formatRelativeTime(summary.updatedAtMs)}</dd>
        </div>
      </dl>

      <div className="task-peek-foot">
        <button
          type="button"
          className="button button-sm button-primary task-peek-open"
          onClick={openFullTask}
        >
          <span>Open task</span>
          <ArrowUpRight size={13} strokeWidth={1.75} aria-hidden="true" />
        </button>
      </div>
    </div>
  );
}
