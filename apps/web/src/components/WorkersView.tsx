/**
 * Workers & Pairing — Overview-first full-width Worker list with an on-demand
 * right-side Detail Drawer.
 *
 * Optimized for observing and comparing ~6–8 Workers simultaneously:
 * - Header: online count, aggregate free capacity, status filters, Pair Worker, Close.
 * - Full-width list: one compact row per Worker (Identity | Concurrency | Execution Overview).
 * - Right-side Drawer: opens on click and keeps the Overview visible behind/beside it.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { KeyboardEvent as ReactKeyboardEvent } from "react";
import { Plus, X } from "lucide-react";

import type {
  RotateWorkerResponse,
  SnapshotTaskSummary,
  WorkerDetail,
  WorkerRecord,
  WorkerUpdateRequest,
  WorkerUpdateResponse,
} from "../api/types";
import { WorkerRow } from "./workers/WorkerCard";
import { WorkerDetailCanvas } from "./workers/WorkerSummary";
import type { FetchWorkerMetricsHistory } from "./workers/useWorkerMetricsHistory";
import {
  WORKER_FILTERS,
  sortWorkers,
  workerCounts,
  workerFilterCounts,
  workerSlotsFree,
  workerState,
} from "./workers/workerFilters";
import type { WorkerFilter } from "./workers/workerFilters";
import { isWorkerOnline } from "../model/workerPresence";
import { useEscapeLayer } from "../state/useEscapeLayer";

const NO_TASKS: readonly SnapshotTaskSummary[] = [];

/** The same membership rule the status filter pills apply to the visible list. */
function workerMatchesFilter(worker: WorkerRecord, filter: WorkerFilter): boolean {
  return filter === "all" || workerState(worker) === filter;
}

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
  readonly onFetchWorkerMetricsHistory?: FetchWorkerMetricsHistory;
  readonly onSelectTask: (taskId: string) => void;
  /** Narrow the workspace to one Worker's Tasks and close the overlay. */
  readonly onFocusWorker?: (workerId: string) => void;
  /** Optional Worker to open directly in the Detail Drawer. */
  readonly focusWorkerId?: string | null;
  readonly onOpenPairing: () => void;
  readonly onCopyText: (label: string, text: string) => void;
  /** Close the Workers overlay. */
  readonly onClose: () => void;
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
    onFetchWorkerMetricsHistory,
    onFocusWorker,
    focusWorkerId = null,
    onSelectTask,
    onOpenPairing,
    onCopyText,
    onClose,
  } = props;

  const [filter, setFilter] = useState<WorkerFilter>("all");
  const [selectedId, setSelectedId] = useState<string | null>(focusWorkerId);
  const listRef = useRef<HTMLDivElement>(null);

  const visible = useMemo(
    () => sortWorkers(workers.filter((worker) => workerMatchesFilter(worker, filter))),
    [workers, filter],
  );

  /* A user-initiated filter change drops a Drawer whose Worker the new filter
     excludes; data-driven updates and focusWorkerId keep it (see below). */
  const changeFilter = useCallback(
    (next: WorkerFilter) => {
      setFilter(next);
      setSelectedId((current) => {
        if (current === null) return null;
        const selectedWorker = workers.find((worker) => worker.workerId === current);
        return selectedWorker !== undefined && workerMatchesFilter(selectedWorker, next)
          ? current
          : null;
      });
    },
    [workers],
  );

  /* Keep the Drawer open on the selected Worker while it is still enrolled
     (e.g., credential rotation disconnects it so an Online filter drops it,
     but the one-time secret must stay visible). Open directly if focusWorkerId
     is passed; otherwise start with the unobstructed Overview. */
  useEffect(() => {
    setSelectedId((current) => {
      if (current !== null && workers.some((worker) => worker.workerId === current)) {
        return current;
      }
      if (focusWorkerId !== null && workers.some((worker) => worker.workerId === focusWorkerId)) {
        return focusWorkerId;
      }
      return null;
    });
  }, [workers, focusWorkerId]);

  const closeDrawer = useCallback(() => setSelectedId(null), []);

  /* Escape closes the Detail Drawer first via the shared modal stack, leaving
     the Workers overview open (and yielding to PairingCard above it). */
  useEscapeLayer(selectedId !== null, closeDrawer);

  const counts = useMemo(() => workerCounts(workers), [workers]);
  const filterCounts = useMemo(() => workerFilterCounts(counts), [counts]);
  const onlineWorkers = useMemo(
    () => workers.filter((worker) => isWorkerOnline(worker)),
    [workers],
  );
  /* The offline aggregate uses the same classifier as the Offline filter, so a
     pending Worker is counted only under Pending (it is connected but not
     approved for work) and never also as offline. */
  const offlineWorkers = useMemo(
    () => workers.filter((worker) => workerState(worker) === "offline"),
    [workers],
  );
  const onlineSlots = useMemo(() => workerSlotsFree(onlineWorkers), [onlineWorkers]);
  const offlineSlots = useMemo(() => workerSlotsFree(offlineWorkers), [offlineWorkers]);

  const selected = useMemo(
    () => workers.find((worker) => worker.workerId === selectedId) ?? null,
    [workers, selectedId],
  );

  const claimsByWorker = useMemo(() => {
    const claims = new Map<string, SnapshotTaskSummary[]>();
    for (const task of tasks ?? NO_TASKS) {
      if (task.claimedWorkerId === null || task.status !== "dispatched") continue;
      const entry = claims.get(task.claimedWorkerId) ?? [];
      entry.push(task);
      claims.set(task.claimedWorkerId, entry);
    }
    return claims;
  }, [tasks]);

  const selectWorker = useCallback((workerId: string) => {
    setSelectedId((current) => (current === workerId ? null : workerId));
  }, []);

  const onListKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>): void => {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    if (visible.length === 0) return;
    event.preventDefault();
    const currentIndex = visible.findIndex((worker) => worker.workerId === selectedId);
    const direction = event.key === "ArrowDown" ? 1 : -1;
    const nextIndex = Math.min(
      visible.length - 1,
      Math.max(0, (currentIndex < 0 ? 0 : currentIndex) + direction),
    );
    const next = visible[nextIndex];
    if (next === undefined) return;
    setSelectedId(next.workerId);
    const target = listRef.current?.querySelector<HTMLElement>(
      `[data-worker-id="${next.workerId}"]`,
    );
    target?.focus();
  };

  const selectedClaims = selected ? claimsByWorker.get(selected.workerId) : undefined;

  return (
    <section className="workers-view" aria-label="Workers and pairing">
      <header className="workers-telemetry">
        <span className="workers-telemetry-pill" aria-label="Worker telemetry">
          <span className="workers-telemetry-dot" aria-hidden="true" />
          <span className="tabular">
            {counts.online} online · {onlineSlots.free}/{onlineSlots.total} free
          </span>
        </span>
        {offlineWorkers.length === 0 ? null : (
          <span className="workers-telemetry-pill" data-offline="true">
            <span className="tabular">
              {offlineWorkers.length} offline · {offlineSlots.total}{" "}
              {offlineSlots.total === 1 ? "slot" : "slots"} last reported
            </span>
          </span>
        )}
        {counts.pending > 0 ? (
          <button
            type="button"
            className="workers-pending-chip"
            data-tone="pending"
            data-active={filter === "pending" ? "true" : undefined}
            title={
              filter === "pending"
                ? "Show all Workers"
                : "Filter to Workers awaiting approval"
            }
            onClick={() => changeFilter(filter === "pending" ? "all" : "pending")}
          >
            {counts.pending} Pending
          </button>
        ) : null}
        <span className="view-header-spacer" />
        {workers.length > 0 ? (
          <div className="filter-pills" role="group" aria-label="Filter Workers by status">
            {WORKER_FILTERS.map((option) => (
              <button
                key={option.value}
                type="button"
                className="filter-pill"
                data-active={filter === option.value}
                aria-pressed={filter === option.value}
                disabled={option.value !== "all" && filterCounts[option.value] === 0}
                onClick={() => changeFilter(option.value)}
              >
                {option.label} <span className="tabular">{filterCounts[option.value]}</span>
              </button>
            ))}
          </div>
        ) : null}
        {canManage ? (
          <button
            type="button"
            className="button button-sm button-primary worker-pair-trigger"
            aria-haspopup="dialog"
            onClick={onOpenPairing}
          >
            <Plus size={13} strokeWidth={1.75} aria-hidden="true" /> Pair worker
          </button>
        ) : null}
        <button
          type="button"
          className="icon-button worker-drawer-close"
          aria-label="Close Workers"
          title="Close Workers"
          onClick={onClose}
        >
          <X size={15} strokeWidth={1.75} aria-hidden="true" />
        </button>
      </header>

      {workers.length === 0 ? (
        <div className="pane-empty workers-empty">
          <span className="pane-empty-title">No Workers enrolled</span>
          {canManage ? (
            <>
              <span>Pair the first Worker, then start its daemon.</span>
              <button type="button" className="button button-primary" onClick={onOpenPairing}>
                <Plus size={13} strokeWidth={1.75} aria-hidden="true" />
                <span>Pair your first Worker</span>
              </button>
            </>
          ) : null}
        </div>
      ) : visible.length === 0 && selected === null ? (
        <div className="pane-empty workers-empty">
          <span className="pane-empty-title">No matching Workers</span>
          <span>No Worker matches the current status filter.</span>
          <button type="button" className="button button-sm" onClick={() => changeFilter("all")}>
            Clear filter
          </button>
        </div>
      ) : (
        <div className="workers-overview-stage" data-drawer-open={selected !== null ? "true" : undefined}>
          <div className="workers-overview-main">
            <div className="workers-overview-head" aria-hidden="true">
              <span>Worker</span>
              <span>Harnesses</span>
              <span>Concurrency</span>
              <span>Active Tasks</span>
            </div>
            <div
              ref={listRef}
              className="workers-overview-scroll"
              role="listbox"
              aria-label="Workers"
              onKeyDown={onListKeyDown}
            >
              <ul className="workers-overview-list" role="presentation">
                {visible.map((worker, index) => (
                  <WorkerRow
                    key={worker.workerId}
                    worker={worker}
                    assignments={claimsByWorker.get(worker.workerId) ?? NO_TASKS}
                    selected={selectedId === worker.workerId}
                    tabIndex={
                      selectedId === worker.workerId || (selectedId === null && index === 0)
                        ? 0
                        : -1
                    }
                    onSelect={selectWorker}
                    onSelectTask={onSelectTask}
                  />
                ))}
              </ul>
            </div>
          </div>

          {selected !== null ? (
            <aside className="workers-detail-drawer" aria-label={`${selected.name ?? selected.workerId} detail drawer`}>
              <WorkerDetailCanvas
                key={selected.workerId}
                worker={selected}
                tasks={tasks ?? NO_TASKS}
                assignments={selectedClaims ?? NO_TASKS}
                canManage={canManage}
                onApproveWorker={onApproveWorker}
                onRotateWorker={onRotateWorker}
                onRevokeWorker={onRevokeWorker}
                onUpdateWorker={onUpdateWorker}
                onFetchWorkerDetail={onFetchWorkerDetail}
                onFetchWorkerMetricsHistory={onFetchWorkerMetricsHistory}
                onSelectTask={onSelectTask}
                onFocusWorker={onFocusWorker}
                onOpenPairing={onOpenPairing}
                onCopyText={onCopyText}
                onCloseDrawer={closeDrawer}
              />
            </aside>
          ) : null}
        </div>
      )}
    </section>
  );
}
