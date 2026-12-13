/**
 * Fleet Slot capacity summary for the Worker Slots lanes header.
 *
 * Only online Workers that reported `inventory.slots` contribute capacity.
 * `activeTasks` is the authoritative occupancy count; global Snapshot Tasks
 * only decide the Harness hue of an occupied Slot, never how many are occupied.
 * A Worker that has not reported inventory is counted as unreported rather than
 * guessed as zero. Large fleets use proportional bands so no occupancy is lost.
 */

import { useMemo } from "react";

import type { ExecutorKind, SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { EXECUTOR_KIND_LABELS } from "../../format";
import { isClaimedState } from "../../model/taskState";
import { isWorkerSchedulable } from "../../model/workerPresence";

const COLORED_KINDS = ["claude", "codex", "pi"] as const;

type ColoredKind = (typeof COLORED_KINDS)[number];

export type ClusterSlotKind = ColoredKind | "other" | "free";

/** Below this density, render each Slot individually. */
export const MAX_CLUSTER_SEGMENTS = 96;

export interface ClusterKindCount {
  readonly kind: ColoredKind;
  readonly count: number;
}

export interface ClusterSlots {
  /** At least one online Worker reported capacity. */
  readonly reported: boolean;
  readonly totalSlots: number;
  readonly activeSlots: number;
  readonly freeSlots: number;
  readonly segments: readonly ClusterSlotKind[];
  /** Non-zero known Harness kinds among occupied Slots. */
  readonly kindCounts: readonly ClusterKindCount[];
  /** Occupied Slots whose Task has an unknown or neutral Executor kind. */
  readonly otherActive: number;
  /** Online Workers that have not reported inventory yet. */
  readonly unreportedWorkers: number;
}

function isColoredKind(kind: ExecutorKind): kind is ColoredKind {
  return kind === "claude" || kind === "codex" || kind === "pi";
}

function nonNegativeCount(value: number): number {
  return Number.isFinite(value) ? Math.max(0, Math.floor(value)) : 0;
}

export function buildClusterSlots(
  workers: readonly WorkerRecord[],
  tasks: readonly SnapshotTaskSummary[],
  segmentLimit: number = MAX_CLUSTER_SEGMENTS,
): ClusterSlots {
  /* Global Tasks contribute hue only, keyed by the Worker that claimed them. */
  const taskKindsByWorker = new Map<string, Record<ColoredKind, number>>();
  for (const task of tasks) {
    if (
      !isClaimedState(task) ||
      task.claimedWorkerId === null ||
      task.executorKind === null ||
      !isColoredKind(task.executorKind)
    ) {
      continue;
    }
    const kinds = taskKindsByWorker.get(task.claimedWorkerId) ?? {
      claude: 0,
      codex: 0,
      pi: 0,
    };
    kinds[task.executorKind] += 1;
    taskKindsByWorker.set(task.claimedWorkerId, kinds);
  }

  const kindCounts: Record<ColoredKind, number> = { claude: 0, codex: 0, pi: 0 };
  let totalSlots = 0;
  let activeSlots = 0;
  let otherActive = 0;
  let unreportedWorkers = 0;
  let reportedWorkers = 0;

  for (const worker of workers) {
    if (!isWorkerSchedulable(worker)) {
      continue;
    }
    if (worker.inventory === null) {
      unreportedWorkers += 1;
      continue;
    }

    reportedWorkers += 1;
    const slots = nonNegativeCount(worker.inventory.slots);
    const occupied = Math.min(slots, nonNegativeCount(worker.activeTasks));
    totalSlots += slots;
    activeSlots += occupied;

    const reportedKinds = taskKindsByWorker.get(worker.workerId);
    let remaining = occupied;
    for (const kind of COLORED_KINDS) {
      const count = Math.min(remaining, reportedKinds?.[kind] ?? 0);
      if (count > 0) {
        kindCounts[kind] += count;
        remaining -= count;
      }
    }

    otherActive += remaining;
  }

  const freeSlots = totalSlots - activeSlots;
  const entries = COLORED_KINDS.map(kind => ({ kind, count: kindCounts[kind] })).filter(item => item.count);
  const bands = [...entries, { kind: "other" as const, count: otherActive }, { kind: "free" as const, count: freeSlots }]
    .filter(item => item.count);
  return {
    reported: reportedWorkers > 0,
    totalSlots,
    activeSlots,
    freeSlots,
    segments: totalSlots <= segmentLimit ? bands.flatMap(({ kind, count }) => Array<ClusterSlotKind>(count).fill(kind)) : [],
    kindCounts: entries,
    otherActive,
    unreportedWorkers,
  };
}

export interface ClusterSlotSummaryProps {
  readonly workers: readonly WorkerRecord[];
  /** The full loaded Task set; it supplies Harness kinds for occupied Slots. */
  readonly tasks: readonly SnapshotTaskSummary[];
}

export function ClusterSlotSummary({ workers, tasks }: ClusterSlotSummaryProps) {
  const summary = useMemo(() => buildClusterSlots(workers, tasks), [workers, tasks]);

  if (!summary.reported) {
    return (
      <p className="worker-cluster-empty">
        Cluster capacity not reported by online Workers.
      </p>
    );
  }

  const segmentsLabel = [
    `${summary.activeSlots} of ${summary.totalSlots} Slots active`,
    `${summary.freeSlots} free`,
    ...summary.kindCounts.map(
      (entry) => `${EXECUTOR_KIND_LABELS[entry.kind]} ${entry.count}`,
    ),
    summary.otherActive > 0 ? `Other ${summary.otherActive}` : null,
    summary.unreportedWorkers > 0
      ? `${summary.unreportedWorkers} online ${summary.unreportedWorkers === 1 ? "Worker" : "Workers"} unreported`
      : null,
  ]
    .filter((part): part is string => part !== null)
    .join(" · ");

  const coverageNote =
    summary.unreportedWorkers > 0
      ? `${summary.unreportedWorkers} online ${summary.unreportedWorkers === 1 ? "Worker has" : "Workers have"} not reported inventory.`
      : undefined;

  const bands = summary.segments.length ? summary.segments.map(kind => ({ kind, count: 1 })) : [
    ...summary.kindCounts,
    { kind: "other", count: summary.otherActive },
    { kind: "free", count: summary.freeSlots },
  ].filter(item => item.count);

  return (
    <div
      className="worker-cluster"
      role="group"
      aria-label={`Cluster Slot capacity: ${segmentsLabel}`}
      title={coverageNote}
    >
      <span className="worker-cluster-bar" aria-hidden="true">
        {bands.map(({ kind, count }, index) => (
          <span
            key={`${kind}-${index}`}
            className="worker-slot-segment"
            data-kind={kind}
            style={{ flexGrow: count }}
            data-state={kind === "free" ? "free" : "busy"}
          />
        ))}
      </span>

      <span className="worker-cluster-label tabular">
        <span className="worker-cluster-active">
          {summary.activeSlots}/{summary.totalSlots} slots active
        </span>
        <span aria-hidden="true">·</span>
        <span>{summary.freeSlots} free</span>
      </span>

      <span className="worker-cluster-legend">
        {summary.kindCounts.map((entry) => (
          <span
            key={entry.kind}
            className="worker-cluster-legend-item"
            data-kind={entry.kind}
          >
            <span className="worker-cluster-dot" data-kind={entry.kind} aria-hidden="true" />
            {EXECUTOR_KIND_LABELS[entry.kind]}
            <span className="worker-cluster-legend-count tabular">{entry.count}</span>
          </span>
        ))}
        {summary.otherActive > 0 ? (
          <span className="worker-cluster-legend-item" data-kind="other">
            <span className="worker-cluster-dot" data-kind="other" aria-hidden="true" />
            Other
            <span className="worker-cluster-legend-count tabular">{summary.otherActive}</span>
          </span>
        ) : null}
        <span className="worker-cluster-legend-item" data-kind="idle">
          <span className="worker-cluster-dot" data-kind="free" aria-hidden="true" />
          Idle <span className="worker-cluster-legend-count tabular">{summary.freeSlots}</span>
        </span>
      </span>
    </div>
  );
}
