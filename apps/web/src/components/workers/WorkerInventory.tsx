/**
 * Worker inventory presentation: Harness marks, the KPI strip, and the flat
 * inventory summary.
 *
 * The reported inventory is exactly `{ slots, capabilities, executorKinds }`;
 * a capability the Hub does not list is shown in `unknownCapabilities` and is
 * flagged, because it can never match a Task requirement. The first configured
 * executor kind is the default one.
 */

import { Terminal } from "lucide-react";

import type { ExecutorKind, WorkerRecord } from "../../api/types";
import { EXECUTOR_KIND_LABELS, formatCount, isUnknownCapability } from "../../format";
import { workerCapabilities, workerExecutorKinds, workerSlots } from "../../model/workerInventory";
import claude from "../../assets/harness-icons/claude-code-color.svg";
import codex from "../../assets/harness-icons/codex-color.svg";
import pi from "../../assets/harness-icons/pi.svg";
import type { WorkerCounts } from "./workerFilters";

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

export function KpiStrip({ registered, online, offline, pending, slots }: WorkerCounts) {
  const cells: readonly { readonly label: string; readonly value: number }[] = [
    { label: "Registered", value: registered },
    { label: "Online", value: online },
    { label: "Awaiting approval", value: pending },
    { label: "Offline", value: offline },
    { label: "Slots", value: slots },
  ];
  return (
    <div className="kpi-strip" aria-label="Worker hardware summary">
      {cells.map((cell) => (
        <div className="kpi-cell" key={cell.label}>
          <span className="kpi-value tabular">{formatCount(cell.value)}</span>
          <span className="kpi-label">{cell.label}</span>
        </div>
      ))}
    </div>
  );
}

/** Capability chips, flagging names the Worker reports that the Hub does not list. */
export function CapabilityChips({
  capabilities,
  unknownCapabilities,
}: {
  readonly capabilities: readonly string[];
  readonly unknownCapabilities: readonly string[];
}) {
  if (capabilities.length === 0) {
    return <span className="cell-empty">—</span>;
  }
  return (
    <span className="capability-list">
      {capabilities.map((name) => {
        const unknown = isUnknownCapability(name, unknownCapabilities);
        return (
          <span
            className="capability-chip"
            key={name}
            data-unknown={unknown ? "true" : undefined}
            title={
              unknown
                ? `${name} is not in the Hub capability list, so no Task can require it`
                : name
            }
          >
            {unknown ? (
              <span className="state-dot" data-state="unavailable" aria-hidden="true" />
            ) : null}
            {name}
            {unknown ? <span className="capability-flag">unknown</span> : null}
          </span>
        );
      })}
    </span>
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
        Reported inventory for {worker.workerId}: Slots, capabilities, and executor kinds
      </caption>
      <thead>
        <tr>
          <th scope="col">Slots</th>
          <th scope="col">Capabilities</th>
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
            <CapabilityChips
              capabilities={workerCapabilities(worker)}
              unknownCapabilities={worker.unknownCapabilities}
            />
          </td>
          <td>
            <ExecutorKindList kinds={workerExecutorKinds(worker)} />
          </td>
        </tr>
      </tbody>
    </table>
  );
}
