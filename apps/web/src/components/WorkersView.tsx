/**
 * Workers & Pairing — the enrolled Worker inventory shared by the drawer.
 *
 * Three bands, top to bottom: a KPI strip, the status filter and search, and
 * the Worker cards with their flat reported inventory and live Slot assignments.
 * The drawer header owns pairing, so this view never issues a code.
 *
 * Trust is explicit. A pending Worker can connect but never claims until an
 * Admin approves it. The Hub schedules against the latest reported inventory, so
 * the cards show it verbatim; a capability the Hub does not list is flagged.
 */

import { useMemo, useState } from "react";

import type {
  RotateWorkerResponse,
  SnapshotTaskSummary,
  WorkerDetail,
  WorkerRecord,
  WorkerUpdateRequest,
  WorkerUpdateResponse,
} from "../api/types";
import { WorkerCard } from "./workers/WorkerCard";
import { KpiStrip } from "./workers/WorkerInventory";
import {
  WORKER_FILTERS,
  sortWorkers,
  workerCounts,
  workerFilterCounts,
  workerMatchesQuery,
  workerState,
} from "./workers/workerFilters";
import type { WorkerFilter } from "./workers/workerFilters";

const NO_TASKS: readonly SnapshotTaskSummary[] = [];

export interface WorkersViewProps {
  readonly workers: readonly WorkerRecord[];
  readonly tasks?: readonly SnapshotTaskSummary[];
  readonly canManage: boolean;
  readonly onApproveWorker: (workerId: string) => Promise<void>;
  readonly onRotateWorker: (workerId: string) => Promise<RotateWorkerResponse>;
  readonly onRevokeWorker: (workerId: string) => Promise<void>;
  readonly onUpdateWorker: (
    workerId: string,
    request: WorkerUpdateRequest,
  ) => Promise<WorkerUpdateResponse>;
  readonly onFetchWorkerDetail: (workerId: string) => Promise<WorkerDetail>;
  readonly onSelectTask: (taskId: string) => void;
  /** Narrow the workspace to one Worker's Tasks and close the drawer. */
  readonly onFocusWorker?: (workerId: string) => void;
  readonly focusWorkerId?: string | null;
  readonly onOpenPairing: () => void;
  readonly onCopyText: (label: string, text: string) => void;
}

export function WorkersView(props: WorkersViewProps) {
  const {
    workers,
    tasks,
    onApproveWorker,
    canManage,
    onRotateWorker,
    onRevokeWorker,
    onUpdateWorker,
    onFetchWorkerDetail,
    onFocusWorker,
    focusWorkerId = null,
    onSelectTask,
    onOpenPairing,
    onCopyText,
  } = props;

  const [filter, setFilter] = useState<WorkerFilter>("all");
  const [query, setQuery] = useState("");
  const trimmedQuery = query.trim().toLowerCase();

  const visible = useMemo(
    () =>
      sortWorkers(
        workers.filter(
          (worker) =>
            (filter === "all" || workerState(worker) === filter) &&
            workerMatchesQuery(worker, trimmedQuery),
        ),
      ),
    [workers, filter, trimmedQuery],
  );

  const counts = useMemo(() => workerCounts(workers), [workers]);
  const filterCounts = useMemo(() => workerFilterCounts(counts), [counts]);

  /**
   * Live claims per Worker, from the bounded Snapshot summaries. A Task keeps its
   * claim after it ends, so a `finished` Task is shown once more as a recent finish
   * and only `dispatched`/`finished` Tasks belong to a Slot view.
   */
  const claimsByWorker = useMemo(() => {
    const claims = new Map<
      string,
      { assignments: SnapshotTaskSummary[]; finishes: SnapshotTaskSummary[] }
    >();
    for (const task of tasks ?? NO_TASKS) {
      if (task.claimedWorkerId === null) continue;
      if (task.status !== "dispatched" && task.status !== "finished") continue;
      const entry = claims.get(task.claimedWorkerId) ?? { assignments: [], finishes: [] };
      if (task.status === "dispatched") entry.assignments.push(task);
      else entry.finishes.push(task);
      claims.set(task.claimedWorkerId, entry);
    }
    return claims;
  }, [tasks]);

  return (
    <section className="workers-view" aria-label="Workers and pairing">
      <div className="workers-scroll">
        <KpiStrip {...counts} active={filter} onSelect={setFilter} />

        {workers.length > 0 ? (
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
                  {option.label} {filterCounts[option.value]}
                </button>
              ))}
            </div>
            <span className="view-header-spacer" />
            <input
              className="input view-search"
              type="search"
              data-view-search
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
            {canManage && <span>Pair a host, then start its Worker daemon.</span>}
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
            {visible.map((worker, index) => {
              const claims = claimsByWorker.get(worker.workerId);
              return (
                <WorkerCard
                  key={worker.workerId}
                  worker={worker}
                  defaultExpanded={index === 0}
                  assignments={claims?.assignments ?? NO_TASKS}
                  recentFinishes={claims?.finishes ?? NO_TASKS}
                  canManage={canManage}
                  onApproveWorker={onApproveWorker}
                  onRotateWorker={onRotateWorker}
                  onRevokeWorker={onRevokeWorker}
                  onUpdateWorker={onUpdateWorker}
                  onFetchWorkerDetail={onFetchWorkerDetail}
                  onSelectTask={onSelectTask}
                  onFocusWorker={onFocusWorker}
                  focused={focusWorkerId === worker.workerId}
                  onOpenPairing={onOpenPairing}
                  onCopyText={onCopyText}
                />
              );
            })}
          </div>
        )}
      </div>
    </section>
  );
}
