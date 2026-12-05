/**
 * Worker inventory presentation: Harness marks and compact capacity meters.
 *
 * The reported inventory is `{ slots, capabilities, executors }`. The UI
 * emphasizes concurrency capacity (`active / total`) rather than individual
 * slot indices; an offline Worker always reads "last known", never live usage.
 */

import type { CSSProperties } from "react";
import { Terminal } from "lucide-react";

import type { ExecutorKind, SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { EXECUTOR_KIND_LABELS } from "../../format";
import { workerSlots } from "../../model/workerInventory";
import { isWorkerOnline } from "../../model/workerPresence";
import claude from "../../assets/harness-icons/claude-code-color.svg";
import codex from "../../assets/harness-icons/codex-color.svg";

const HARNESS_MARKS: Partial<Record<ExecutorKind, string>> = { claude, codex };

export function harnessName(kind: ExecutorKind): string {
  return kind === "process" ? "Local process" : EXECUTOR_KIND_LABELS[kind];
}

export function HarnessGlyph({ kind }: { readonly kind: ExecutorKind }) {
  if (kind === "pi") {
    return <span className="worker-brand-mark pi-brand-mark" data-kind="pi" aria-hidden="true" />;
  }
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

export interface SlotDotsProps {
  readonly worker: WorkerRecord;
  /** Dispatched claims loaded into the bounded Snapshot read model. */
  readonly assignments: readonly SnapshotTaskSummary[];
}

/**
 * Compact capacity gauge (`active / capacity`) for fleet strips and worker rows.
 * Replaces per-slot square arrays so high-concurrency hosts stay fixed-width.
 */
export function CapacityMeter({ worker, assignments }: SlotDotsProps) {
  const capacity = workerSlots(worker);
  const online = isWorkerOnline(worker);
  if (capacity === 0) {
    return (
      <span className="worker-capacity-compact" data-empty="true" aria-label="No reported capacity" title="No reported capacity">
        <span className="worker-capacity-rail" />
        <span className="worker-capacity-fraction tabular">0</span>
      </span>
    );
  }

  const busy = Math.max(worker.activeTasks, assignments.length);
  const pct = online ? Math.min(100, Math.round((busy / capacity) * 100)) : 0;
  const full = online && busy >= capacity;
  const label = online
    ? `Capacity: running ${busy} / ${capacity}`
    : `Offline · last reported capacity ${capacity}`;

  return (
    <span
      className="worker-capacity-compact"
      data-online={online ? "true" : "false"}
      data-full={full ? "true" : undefined}
      aria-label={label}
      title={label}
    >
      <span className="worker-capacity-rail" aria-hidden="true">
        <span
          className="worker-capacity-fill"
          style={{ "--cap-pct": `${pct}%` } as CSSProperties}
        />
      </span>
      <span className="worker-capacity-fraction tabular">
        {online ? `${busy}/${capacity}` : `${capacity}`}
      </span>
    </span>
  );
}

export const SlotDots = CapacityMeter;
