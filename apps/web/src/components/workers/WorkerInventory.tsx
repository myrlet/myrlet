/**
 * Worker inventory presentation: Harness marks and the segmented Slot dots.
 *
 * The reported inventory is `{ slots, capabilities, executorKinds }`. Dots and
 * rows are driven by the reported Slot count plus the dispatched Task summaries
 * in the bounded Snapshot; an offline Worker always reads "last known", never a
 * live occupation fact. The first configured executor kind is the default one.
 */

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

interface SlotDot {
  readonly slotId: string;
  readonly state: "occupied" | "available" | "last-known";
  readonly title: string;
}

/**
 * One dot per reported Slot. A loaded dispatched Task fills its Slot; an empty
 * Slot stays hollow; an offline Worker shows every Slot as its last-known value.
 * The Hub's `activeTasks` count is authoritative for capacity, but only a
 * dispatched Task summary proves which Slot is occupied.
 */
export function SlotDots({ worker, assignments }: SlotDotsProps) {
  const capacity = workerSlots(worker);
  if (capacity === 0) {
    return (
      <span className="worker-slot-dots" data-empty="true" aria-label="No Slots reported">
        <span className="worker-slot-dot" data-state="empty" title="No Slots reported" />
      </span>
    );
  }

  const online = isWorkerOnline(worker);
  const bySlot = new Map(
    assignments.flatMap((task) => (task.slotId !== null ? [[task.slotId, task] as const] : [])),
  );
  const dots: SlotDot[] = Array.from({ length: capacity }, (_value, index) => {
    const slotId = `slot-${index + 1}`;
    if (!online) {
      return { slotId, state: "last-known", title: `${slotId} · last known` };
    }
    const task = bySlot.get(slotId);
    if (task !== undefined) {
      return { slotId, state: "occupied", title: `${slotId} · occupied · ${task.title}` };
    }
    return { slotId, state: "available", title: `${slotId} · available` };
  });

  return (
    <span className="worker-slot-dots" data-online={online} aria-label={`${capacity} reported Slots`}>
      {dots.map((dot) => (
        <span
          key={dot.slotId}
          className="worker-slot-dot"
          data-state={dot.state}
          title={dot.title}
        />
      ))}
    </span>
  );
}
