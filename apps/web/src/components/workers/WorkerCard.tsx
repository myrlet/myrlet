/**
 * One row in the Workers master list.
 *
 * The row is a `listbox` option: it shows the executor mark inside a presence
 * badge, the Worker label, its short ID and relative last contact, and one Slot
 * dot per reported Slot. It presents Hub facts only — a dispatched Task summary
 * proves an occupied Slot; an empty Slot stays hollow; an offline Worker's dots
 * read "last known".
 */

import type { ExecutorKind, SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { formatRelativeTime } from "../../format";
import { workerExecutorKinds } from "../../model/workerInventory";
import { isWorkerOnline, workerLabel } from "../../model/workerPresence";
import { HarnessGlyph, SlotDots } from "./WorkerInventory";
import { shortWorkerId, workerState } from "./workerFilters";
import type { WorkerFilter } from "./workerFilters";

export interface WorkerRowProps {
  readonly worker: WorkerRecord;
  /** Dispatched claims loaded into the bounded Snapshot read model. */
  readonly assignments: readonly SnapshotTaskSummary[];
  readonly selected: boolean;
  /** Roving tabindex: only the selected (or first) option is tabbable. */
  readonly tabIndex: number;
  readonly onSelect: (workerId: string) => void;
}

const PRESENCE_LABELS: Record<Exclude<WorkerFilter, "all">, string> = {
  approved: "Online",
  pending: "Awaiting approval",
  offline: "Offline",
  revoked: "Revoked",
};

function presenceLabel(worker: WorkerRecord): string {
  return PRESENCE_LABELS[workerState(worker)];
}

export function WorkerRow({ worker, assignments, selected, tabIndex, onSelect }: WorkerRowProps) {
  const kinds = workerExecutorKinds(worker);
  const primary: ExecutorKind = kinds[0] ?? "process";
  const online = isWorkerOnline(worker);
  const state = workerState(worker);

  return (
    <li role="presentation">
      <button
        type="button"
        role="option"
        className="worker-row"
        aria-selected={selected}
        aria-label={`${workerLabel(worker)} — ${presenceLabel(worker)}`}
        tabIndex={tabIndex}
        data-worker-id={worker.workerId}
        data-state={state}
        onClick={() => onSelect(worker.workerId)}
      >
        <span className="worker-row-badge" data-state={state} aria-hidden="true">
          <HarnessGlyph kind={primary} />
          <span className="worker-row-presence" data-state={online ? "online" : state} />
        </span>
        <span className="worker-row-identity">
          <span className="worker-row-name">{workerLabel(worker)}</span>
          <span className="worker-row-meta tabular">
            <span className="mono">{shortWorkerId(worker.workerId)}</span>
            <span aria-hidden="true">·</span>
            <span
              title={
                worker.lastSeenAtMs == null
                  ? "Last Hub contact unknown"
                  : `Last Hub contact ${new Date(worker.lastSeenAtMs).toISOString()}`
              }
            >
              {worker.lastSeenAtMs == null ? "Unknown" : formatRelativeTime(worker.lastSeenAtMs)}
            </span>
          </span>
        </span>
        <SlotDots worker={worker} assignments={assignments} />
      </button>
    </li>
  );
}