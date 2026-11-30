/**
 * Worker inventory presentation: Harness marks, the KPI strip, and the flat
 * inventory summary.
 *
 * The reported inventory is `{ slots, capabilities, executorKinds }`; the
 * capability chips live on the summary, so this inventory table keeps only the
 * Slot count and executor kinds. The first configured executor kind is the
 * default one.
 */

import { Terminal } from "lucide-react";

import type { ExecutorKind, WorkerRecord } from "../../api/types";
import { EXECUTOR_KIND_LABELS, formatCount } from "../../format";
import { workerExecutorKinds, workerSlots } from "../../model/workerInventory";
import claude from "../../assets/harness-icons/claude-code-color.svg";
import codex from "../../assets/harness-icons/codex-color.svg";
import pi from "../../assets/harness-icons/pi.svg";
import type { WorkerCounts, WorkerFilter } from "./workerFilters";

const HARNESS_MARKS: Partial<Record<ExecutorKind, string>> = { claude, codex, pi };

export function harnessName(kind: ExecutorKind): string {
  return kind === "process" ? "Local process" : EXECUTOR_KIND_LABELS[kind];
}

export function HarnessGlyph({ kind }: { readonly kind: ExecutorKind }) {
  const mark = HARNESS_MARKS[kind];
  return mark ? (
    <img
      className="worker-brand-mark"
      data-kind={kind}
      alt=""
      width="20"
      height="20"
      src={mark}
    />
  ) : (
    <Terminal
      className="worker-harness-mark"
      data-kind="process"
      size={20}
      aria-hidden="true"
    />
  );
}

export function HarnessLabel({ kind }: { readonly kind: ExecutorKind }) {
  return (
    <span className="worker-harness-label">
      <span className="worker-harness-icon" aria-hidden="true">
        <HarnessGlyph kind={kind} />
      </span>
      <span className="worker-harness-name">{harnessName(kind)}</span>
    </span>
  );
}

export interface KpiStripProps extends WorkerCounts {
  readonly active: WorkerFilter;
  readonly onSelect: (filter: WorkerFilter) => void;
}

export function KpiStrip({ registered, online, offline, pending, slots, active, onSelect }: KpiStripProps) {
  /* Slots is a capacity fact, not a Worker state: it maps to no filter, so its
     cell stays a plain fact instead of pretending to select something. */
  const cells: readonly {
    readonly label: string;
    readonly value: number;
    readonly filter: WorkerFilter | null;
  }[] = [
    { label: "Registered", value: registered, filter: "all" },
    { label: "Online", value: online, filter: "approved" },
    { label: "Pending", value: pending, filter: "pending" },
    { label: "Offline", value: offline, filter: "offline" },
    { label: "Slots", value: slots, filter: null },
  ];
  return (
    <div className="kpi-strip" aria-label="Worker hardware summary">
      {cells.map((cell) =>
        cell.filter === null ? (
          <div className="kpi-cell" key={cell.label}>
            <span className="kpi-value tabular">{formatCount(cell.value)}</span>
            <span className="kpi-label">{cell.label}</span>
          </div>
        ) : (
          <button
            type="button"
            className="kpi-cell"
            key={cell.label}
            data-active={active === cell.filter}
            aria-pressed={active === cell.filter}
            onClick={() => onSelect(cell.filter!)}
          >
            <span className="kpi-value tabular">{formatCount(cell.value)}</span>
            <span className="kpi-label">{cell.label}</span>
          </button>
        ),
      )}
    </div>
  );
}

/** Executor kinds in configured order; the first is the default. */
export function ExecutorKindList({ kinds }: { readonly kinds: readonly ExecutorKind[] }) {
  if (kinds.length === 0) {
    return <span className="cell-empty">—</span>;
  }
  return (
    <span className="capability-list">
      {kinds.map((kind, index) => (
        <span
          className="capability-chip"
          key={kind}
          title={index === 0 ? `${harnessName(kind)} (default)` : harnessName(kind)}
        >
          {EXECUTOR_KIND_LABELS[kind]}
          {index === 0 ? <span className="cell-muted"> · default</span> : null}
        </span>
      ))}
    </span>
  );
}

/** The flat inventory table shown on every Worker card. */
export function InventorySummary({ worker }: { readonly worker: WorkerRecord }) {
  const slots = workerSlots(worker);
  return (
    <table className="slot-table">
      <caption className="visually-hidden">
        Reported inventory for {worker.workerId}: Slots and executor kinds
      </caption>
      <thead>
        <tr>
          <th scope="col">Slots</th>
          <th scope="col">Executors</th>
        </tr>
      </thead>
      <tbody>
        <tr>
          <td className="tabular" data-inventory="slots">
            {worker.inventory === null ? (
              <span className="cell-empty" title="This Worker has not reported an inventory yet">
                Not reported
              </span>
            ) : slots === 0 ? (
              <span className="cell-empty" title="A Worker with no Slots never claims">
                0 — never claims
              </span>
            ) : (
              `${slots} · slot-1…slot-${slots}`
            )}
          </td>
          <td>
            <ExecutorKindList kinds={workerExecutorKinds(worker)} />
          </td>
        </tr>
      </tbody>
    </table>
  );
}
