/**
 * Workers & Pairing — the master–detail inventory shared by the wide overlay.
 *
 * The header is a single telemetry row: a live online/offline/Slots-free pill, an
 * amber pending chip when any Worker awaits approval, the status filter pills
 * with their counts, the pairing trigger, and the close button. Below it, a
 * fixed-width master list on the left stays online-first and a detail canvas on
 * the right opens the selected Worker without any nested accordion.
 *
 * Trust is explicit. A pending Worker can connect but never claims until an
 * Admin approves it. Inventory is shown verbatim; a capability the Hub does not
 * list is flagged. The Hub schedules against the latest reported inventory.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { KeyboardEvent as ReactKeyboardEvent } from "react";
import { ArrowLeft, Plus } from "lucide-react";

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
  /** The Worker the workspace is currently focused on, if any. */
  readonly focusWorkerId?: string | null;
  readonly onOpenPairing: () => void;
  readonly onCopyText: (label: string, text: string) => void;
  /** Close the overlay; the header's `×` delegates here. */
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
    onFocusWorker,
    focusWorkerId = null,
    onSelectTask,
    onOpenPairing,
    onCopyText,
    onClose,
  } = props;

  const [filter, setFilter] = useState<WorkerFilter>("all");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const listRef = useRef<HTMLDivElement>(null);

  const visible = useMemo(
    () => sortWorkers(workers.filter((worker) => filter === "all" || workerState(worker) === filter)),
    [workers, filter],
  );

  /* Keep the detail canvas on the selected Worker while it is still enrolled:
     a credential rotation disconnects it, so an Online filter no longer lists
     it, but the one-time new credential must stay on screen. Otherwise follow
     the workspace focus when it names a visible row, then the first row. */
  useEffect(() => {
    setSelectedId((current) => {
      if (current !== null && workers.some((worker) => worker.workerId === current)) {
        return current;
      }
      if (focusWorkerId !== null && visible.some((worker) => worker.workerId === focusWorkerId)) {
        return focusWorkerId;
      }
      return visible[0]?.workerId ?? null;
    });
  }, [workers, visible, focusWorkerId]);

  const counts = useMemo(() => workerCounts(workers), [workers]);
  const filterCounts = useMemo(() => workerFilterCounts(counts), [counts]);
  const onlineWorkers = useMemo(
    () => workers.filter((worker) => isWorkerOnline(worker)),
    [workers],
  );
  const offlineWorkers = useMemo(
    () => workers.filter((worker) => !isWorkerOnline(worker) && !worker.revoked),
    [workers],
  );
  const onlineSlots = useMemo(() => workerSlotsFree(onlineWorkers), [onlineWorkers]);
  const offlineSlots = useMemo(() => workerSlotsFree(offlineWorkers), [offlineWorkers]);

  const selected = useMemo(
    () => workers.find((worker) => worker.workerId === selectedId) ?? null,
    [workers, selectedId],
  );

  /* Dispatched claims per Worker: occupied Slots and their detail rows. */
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

  const selectWorker = useCallback((workerId: string) => setSelectedId(workerId), []);

  /* Roving keyboard: ArrowUp/ArrowDown moves the selection while focus is in the
     list, and the newly selected row keeps focus. */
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
            {counts.online} 在线 · {onlineSlots.free}/{onlineSlots.total} Slots 可用
          </span>
        </span>
        {offlineWorkers.length === 0 ? null : (
          <span className="workers-telemetry-pill" data-offline="true">
            <span className="tabular">
              {offlineWorkers.length} 离线 · 上次报告 {offlineSlots.total} Slots
            </span>
          </span>
        )}
        {counts.pending > 0 ? (
          <span className="workers-pending-chip" data-tone="pending">
            {counts.pending} Pending
          </span>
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
                onClick={() => setFilter(option.value)}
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
          aria-label="返回任务"
          title="返回任务"
          onClick={onClose}
        >
          <ArrowLeft size={15} strokeWidth={1.75} aria-hidden="true" />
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
                <span>配对第一台 Worker</span>
              </button>
            </>
          ) : null}
        </div>
      ) : visible.length === 0 && selected === null ? (
        <div className="pane-empty workers-empty">
          <span className="pane-empty-title">No matching Workers</span>
          <span>No Worker matches the current status filter.</span>
          <button type="button" className="button button-sm" onClick={() => setFilter("all")}>
            Clear filter
          </button>
        </div>
      ) : (
        <div className="workers-master-detail">
          <div
            ref={listRef}
            className="workers-master"
            role="listbox"
            aria-label="Workers"
            onKeyDown={onListKeyDown}
          >
            <ul className="workers-master-list" role="presentation">
              {visible.map((worker) => (
                <WorkerRow
                  key={worker.workerId}
                  worker={worker}
                  assignments={claimsByWorker.get(worker.workerId) ?? NO_TASKS}
                  selected={selectedId === worker.workerId}
                  tabIndex={selectedId === worker.workerId ? 0 : -1}
                  onSelect={selectWorker}
                />
              ))}
            </ul>
          </div>
          <div className="workers-detail">
            {selected === null ? (
              <div className="pane-empty">
                <span className="pane-empty-title">Select a Worker</span>
              </div>
            ) : (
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
                onSelectTask={onSelectTask}
                onFocusWorker={onFocusWorker}
                onOpenPairing={onOpenPairing}
                onCopyText={onCopyText}
              />
            )}
          </div>
        </div>
      )}
    </section>
  );
}
