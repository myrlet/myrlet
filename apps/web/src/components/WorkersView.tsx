import { useMemo, useState } from "react";

import type {
  PermissionTier,
  RotateWorkerResponse,
  SnapshotTaskSummary,
  WorkerDetail,
  WorkerRecord,
} from "../api/types";
import { WorkerCard } from "./workers/WorkerCard";
import {
  WORKER_FILTERS,
  workerMatchesQuery,
  workerState,
} from "./workers/workerFilters";
import type { WorkerFilter } from "./workers/workerFilters";

const NO_TASKS: readonly SnapshotTaskSummary[] = [];

export interface WorkersViewProps {
  readonly workers: readonly WorkerRecord[];
  readonly tasks?: readonly SnapshotTaskSummary[];
  /** Read one Worker's detail; revision and report come from that single response. */
  readonly fetchWorkerDetail: (workerId: string) => Promise<WorkerDetail>;
  /** Bumped by an explicit Refresh so each card reloads its displayed Detail. */
  readonly refreshTick: number;
  readonly canManage: boolean;
  readonly onApproveWorker: (workerId: string) => Promise<void>;
  readonly onApplyWorkerConfig: (workerId: string, revision: number) => Promise<void>;
  readonly onRotateWorker: (workerId: string) => Promise<RotateWorkerResponse>;
  readonly onRevokeWorker: (workerId: string) => Promise<void>;
  readonly onUpdateWorkerPermissionTier?: (workerId: string, tier: PermissionTier) => Promise<void>;
  readonly onCopyText: (label: string, text: string) => void;
}

export function WorkersView(props: WorkersViewProps) {
  const {
    workers,
    fetchWorkerDetail,
    refreshTick,
    onApproveWorker,
    onApplyWorkerConfig,
    onRotateWorker,
    onRevokeWorker,
    onUpdateWorkerPermissionTier,
    onCopyText,
  } = props;

  const [filter, setFilter] = useState<WorkerFilter>("all");
  const [query, setQuery] = useState("");
  const trimmedQuery = query.trim().toLowerCase();

  const filtering = workers.length > 5;
  const visible = useMemo(
    () =>
      filtering ? workers.filter(
        (worker) =>
          (filter === "all" || workerState(worker) === filter) &&
          workerMatchesQuery(worker, trimmedQuery),
      ) : workers,
    [filtering, workers, filter, trimmedQuery],
  );

  const activityByWorker = useMemo(() => {
    const activity = new Map<string, { assignments: SnapshotTaskSummary[]; finishes: SnapshotTaskSummary[] }>();
    for (const task of props.tasks ?? []) {
      const delivery = task.currentDelivery;
      if (!delivery || (delivery.state !== "accepted" && delivery.state !== "finished")) continue;
      const entry = activity.get(delivery.workerId) ?? { assignments: [], finishes: [] };
      if (delivery.state === "accepted") entry.assignments.push(task);
      else if (task.status === "finished") entry.finishes.push(task);
      activity.set(delivery.workerId, entry);
    }
    return activity;
  }, [props.tasks]);

  return (
    <section className="workers-view" aria-label="Workers and pairing">
      <div className="workers-scroll">
        {filtering ? (
          <div className="workers-toolbar">
            <div className="filter-pills" role="group" aria-label="Filter Workers by status">
              {WORKER_FILTERS.map((option) => (
                <button
                  key={option.value}
                  type="button"
                  className="filter-pill"
                  data-active={filter === option.value}
                  aria-pressed={filter === option.value}
                  onClick={() => setFilter(option.value)}
                >
                  {option.label}
                </button>
              ))}
            </div>
            <input
              className="input view-search"
              type="search"
              aria-label="Search workers"
              placeholder="Search workers…"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
            />
          </div>
        ) : null}

        {workers.length === 0 ? (
          <div className="pane-empty">
            <span className="pane-empty-title">No Workers enrolled</span>
            {props.canManage && <span>Pair a host, then start its Worker daemon.</span>}
          </div>
        ) : visible.length === 0 ? (
          <div className="pane-empty">
            <span className="pane-empty-title">No matching Workers</span>
            <span>No Worker matches the current status filter or search.</span>
            <button
              type="button"
              className="button button-sm"
              onClick={() => {
                setFilter("all");
                setQuery("");
              }}
            >
              Clear filters
            </button>
          </div>
        ) : (
          <div className="worker-equipment-list">
            {visible.map((worker, index) => (
              <WorkerCard
                key={worker.workerId}
                worker={worker}
                defaultExpanded={index === 0}
                assignments={activityByWorker.get(worker.workerId)?.assignments ?? NO_TASKS}
                recentFinishes={activityByWorker.get(worker.workerId)?.finishes ?? NO_TASKS}
                canManage={props.canManage}
                fetchWorkerDetail={fetchWorkerDetail}
                refreshTick={refreshTick}
                onApproveWorker={onApproveWorker}
                onApplyWorkerConfig={onApplyWorkerConfig}
                onRotateWorker={onRotateWorker}
                onRevokeWorker={onRevokeWorker}
                onUpdateWorkerPermissionTier={onUpdateWorkerPermissionTier}
                onCopyText={onCopyText}
              />
            ))}
          </div>
        )}
      </div>
    </section>
  );
}
