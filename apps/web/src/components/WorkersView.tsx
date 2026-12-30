import { Button } from "../shared/ui/Button";
import "./workers/inventory.css";
import { MasterDetail } from "../shared/ui/PanelLayout";
import { useDeferredValue, useEffect, useMemo, useRef, useState } from "react";

import { useWorkspaceStore } from "../state/useWorkspaceStore";
import { Plus, Search } from "lucide-react";
import { workerLabel } from "../model/workerPresence";

import type {
  RotateWorkerResponse,
  SnapshotTaskSummary,
  WorkerDetail,
  WorkerRecord,
  WorkerUpdateRequest,
  WorkerUpdateResponse,
} from "../api/types";
import { spaceAccess } from "../model/spaceAccess";
import type { SpaceAccessProps } from "./workers/SpaceAccess";
import { WorkerRow } from "./workers/WorkerCard";
import { WorkerDetailCanvas } from "./workers/WorkerSummary";
import { compareSlotOrder } from "../model/taskRouting";
import { holdsClaim } from "../model/taskState";
import {
  WORKER_FILTERS,
  sortWorkers,
  workerCounts,
  workerFilterCounts,
  workerState,
} from "./workers/workerFilters";
import type { WorkerFilter } from "./workers/workerFilters";

const NO_TASKS: readonly SnapshotTaskSummary[] = [];

/** The same membership rule the status filter pills apply to the visible list. */
function workerMatchesFilter(worker: WorkerRecord, filter: WorkerFilter): boolean {
  return filter === "all" || workerState(worker) === filter;
}

export interface WorkersViewProps {
  readonly access?: SpaceAccessProps;
  readonly workers: readonly WorkerRecord[];
  readonly tasks?: readonly SnapshotTaskSummary[];
  readonly canManage: boolean;
  readonly onApproveWorker: (workerId: string) => Promise<void>;
  readonly onRotateWorker: (workerId: string) => Promise<RotateWorkerResponse>;
  readonly onRevokeWorker: (workerId: string) => Promise<void>;
  readonly onUpdateWorker: (workerId: string, request: WorkerUpdateRequest) => Promise<WorkerUpdateResponse>;
  readonly onFetchWorkerDetail: (workerId: string) => Promise<WorkerDetail>;
  /** `WorkspaceHub.refreshRevision`: reloads the open Worker detail. */
  readonly refreshRevision?: number;
  /** `WorkspaceHub.workerRevision`: reloads the open Worker detail. */
  readonly workerRevision?: number;
  readonly onSelectTask: (taskId: string, order?: string[]) => void;
  /** Narrow the workspace to one Worker's Tasks and close the overlay. */
  readonly onFocusWorker?: (workerId: string) => void;
  readonly onOpenPairing: () => void;
  readonly onCopyText: (label: string, text: string) => void;
}

export function WorkersView(props: WorkersViewProps) {
  const {
    access,
    workers,
    tasks,
    onApproveWorker,
    canManage,
    onRotateWorker,
    onRevokeWorker,
    onUpdateWorker,
    onFetchWorkerDetail,
    refreshRevision,
    workerRevision,
    onFocusWorker,
    onSelectTask,
    onOpenPairing,
    onCopyText,
  } = props;

  const [requestedFilter, setFilter] = useState<WorkerFilter>("all");
  const [searchQuery, setSearchQuery] = useState("");
  const deferredSearchQuery = useDeferredValue(searchQuery);
  const counts = useMemo(() => workerCounts(workers), [workers]);
  const filterCounts = useMemo(() => workerFilterCounts(counts), [counts]);
  const [selectedId, setSelectedId] = useState(() => {
    const { surface } = useWorkspaceStore.getState();
    return surface?.kind === "workers" ? surface.workerId : null;
  });
  const selectedWorker = workers.find(worker => worker.workerId === selectedId);
  const filter = filterCounts[requestedFilter] ? requestedFilter : "all";
  const choices = WORKER_FILTERS.filter(({ value }) => value === "all" || filterCounts[value] > 0);
  const singleStatus = choices.length === 2 ? choices[1] : null;
  const listRef = useRef<HTMLDivElement>(null);

  const normalizedQuery = deferredSearchQuery.trim().toLowerCase();
  const matches = useMemo(
    () =>
      sortWorkers(
        workers.filter((worker) => {
          if (!workerMatchesFilter(worker, filter)) return false;
          if (!normalizedQuery) return true;
          const haystack = [
            workerLabel(worker),
            worker.workerId,
            ...(worker.inventory?.capabilities ?? []),
            ...(worker.inventory?.executors.map((e) => e.kind) ?? []),
          ]
            .join(" ")
            .toLowerCase();
          return haystack.includes(normalizedQuery);
        }),
      ),
    [workers, filter, normalizedQuery],
  );

  // A status change must not silently retarget an operation in the detail pane.
  // Pin the selected row until the operator changes selection or clears the filter.
  const pinned = selectedWorker && !workerMatchesFilter(selectedWorker, filter) ? selectedWorker : null;
  const visible = useMemo(() => pinned ? [pinned, ...matches] : matches, [matches, pinned]);
  const changeFilter = (next: WorkerFilter) => {
    setFilter(next);
    const matches = sortWorkers(workers.filter((w) => workerMatchesFilter(w, next)));
    if (!matches.some((w) => w.workerId === selectedId)) setSelectedId(matches[0]?.workerId ?? null);
  };
  // A connectivity update can remove a worker from a filter during rotation.
  // Keep the selected identity until an explicit switch or unenrollment.
  useEffect(() => {
    if (workers.some((w) => w.workerId === selectedId)) return;
    setSelectedId(visible[0]?.workerId ?? null);
  }, [workers, selectedId, visible, setSelectedId]);

  const selected = selectedWorker ?? visible[0] ?? null;

  const claimsByWorker = useMemo(() => {
    const claims = new Map<string, SnapshotTaskSummary[]>();
    for (const task of tasks ?? NO_TASKS) {
      // Idle and closing claims still occupy a Slot; only terminal states free one.
      if (task.claimedWorkerId === null || !holdsClaim(task)) continue;
      const entry = claims.get(task.claimedWorkerId) ?? [];
      entry.push(task);
      claims.set(task.claimedWorkerId, entry);
    }
    for (const entries of claims.values()) entries.sort(compareSlotOrder);
    return claims;
  }, [tasks]);

  useEffect(() => {
    function move(event: KeyboardEvent) {
      // Pairing keeps this inventory mounted behind the form.
      if (listRef.current?.closest("[hidden]")) return;
      if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey || event.isComposing) return;
      if (
        event.target instanceof Element &&
        event.target.closest(
          "input,textarea,select,[role=slider],[role=dialog]:not(.bench),[role=menu],[contenteditable=true],.worker-inline-panel",
        )
      )
        return;
      const key = event.key.toLowerCase();
      const inList = event.target instanceof Node && listRef.current?.contains(event.target);
      if (!["j", "k", "arrowdown", "arrowup"].includes(key) &&
          !(inList && ["arrowleft", "arrowright", "home", "end"].includes(key))) return;
      const index = visible.findIndex((w) => w.workerId === selected?.workerId);
      const forward = key === "j" || key === "arrowdown" || key === "arrowright";
      const target = key === "home" ? 0 : key === "end" ? visible.length - 1 : index + (forward ? 1 : -1);
      const next = visible[target];
      if (!next) return;
      event.preventDefault();
      setSelectedId(next.workerId);
      listRef.current?.querySelectorAll<HTMLElement>("[role=option]")[visible.indexOf(next)]?.focus();
    }
    const shell = listRef.current?.closest<HTMLElement>(".bench") ?? listRef.current;
    shell?.addEventListener("keydown", move, true);
    return () => shell?.removeEventListener("keydown", move, true);
  }, [selected, visible, setSelectedId]);

  const assignments = selected ? (claimsByWorker.get(selected.workerId) ?? NO_TASKS) : NO_TASKS;
  return (
    <MasterDetail layout="inventory">
      <aside className="fleet-rail" aria-label="Worker inventory">
        <header>
          <h2 className="visually-hidden">Workers</h2>
          {singleStatus && (
            <div className="fleet-filters" role="group" aria-label="Filter Workers by status">
              <button type="button" aria-pressed={filter === singleStatus.value}
                onClick={() => changeFilter(filter === singleStatus.value ? "all" : singleStatus.value)}>
                {singleStatus.label} {filterCounts.all}
              </button>
            </div>
          )}
          {canManage && (
            <Button size="sm" onClick={onOpenPairing}>
              <Plus size={14} />
              Pair worker
            </Button>
          )}
        </header>
        {workers.length > 3 && (
          <label className="list-panel-search mx-2 mb-2">
            <Search size={12} strokeWidth={1.75} aria-hidden="true" />
            <input
              type="search"
              className="list-panel-search-input"
              placeholder="Filter workers…"
              aria-label="Filter workers"
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
            />
          </label>
        )}
        {choices.length > 2 && <div className="fleet-filters" role="group" aria-label="Filter Workers by status">
          {choices.map(
            ({ value, label }) => (
              <button
                key={value}
                type="button"
                aria-pressed={filter === value}
                onClick={() => changeFilter(value)}
              >
                {label} {filterCounts[value]}
              </button>
            ),
          )}
        </div>}
        {pinned && <div className="fleet-pinned" role="status">
          <span>Selected worker outside filter</span>
          <button type="button" className="bench-copy" onClick={() => {
            changeFilter("all");
            listRef.current?.querySelector<HTMLElement>('[aria-selected="true"]')?.focus();
          }}>Show all</button>
        </div>}
        <div role="listbox" aria-label="Workers" ref={listRef} className="fleet-list">
          {visible.map((worker) => (
            <WorkerRow
              key={worker.workerId}
              worker={worker}
              grant={access && access.space.id !== "general" ? spaceAccess(worker, access.space.id, access.grants.value) : null}
              assignments={claimsByWorker.get(worker.workerId) ?? NO_TASKS}
              selected={selected?.workerId === worker.workerId}
              tabIndex={selected?.workerId === worker.workerId ? 0 : -1}
              onSelect={setSelectedId}
            />
          ))}
        </div>
        {!visible.length && <p className="muted">No matching workers.</p>}
      </aside>
      {selected ? (
        <main key={selected.workerId} className="fleet-main">
          <WorkerDetailCanvas
            worker={selected}
            access={access}
            tasks={tasks ?? NO_TASKS}
            assignments={assignments}
            canManage={canManage}
            onApproveWorker={onApproveWorker}
            onRotateWorker={onRotateWorker}
            onRevokeWorker={onRevokeWorker}
            onUpdateWorker={onUpdateWorker}
            onFetchWorkerDetail={onFetchWorkerDetail}
            refreshRevision={refreshRevision}
            workerRevision={workerRevision}
            onSelectTask={(id) =>
              onSelectTask(id, assignments.some((t) => t.id === id) ? assignments.map((t) => t.id) : [id])
            }
            onFocusWorker={onFocusWorker}
            onOpenPairing={onOpenPairing}
            onCopyText={onCopyText}
          />
        </main>
      ) : (
        <p className="reading-empty">No workers enrolled yet.</p>
      )}
    </MasterDetail>
  );
}
