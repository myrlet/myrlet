/**
 * Single source of truth for human-facing facts.
 *
 * Every view renders Task status, cancellation, time, and counts through these
 * helpers so wording and provenance stay truthful and identical everywhere.
 * Notably `finished` reads "Finished" — never "Succeeded", "Completed", or a
 * green checkmark. The wire enum stays English and the visible labels are too.
 * Pure Task Tree projection lives in `model/taskTree.ts`.
 */

import type {
  ActivityStatus,
  CancelState,
  ExecutorKind,
  ProgressSummary,
  RunEndOutcome,
  TaskStatus,
} from "./api/types";

/* --------------------------------------------------------------------- */
/* Task status                                                            */
/* --------------------------------------------------------------------- */

export interface TaskStatusMeta {
  /** Concise visible label. `finished` is always "Finished". */
  readonly label: string;
  /** CSS tone suffix (`data-tone`), also the status token family name. */
  readonly tone: TaskStatus;
  /** Honest one-line meaning of the state. */
  readonly description: string;
  /** `finished` and `cancelled` never change again. */
  readonly terminal: boolean;
}

export const TASK_STATUS_META: Readonly<Record<TaskStatus, TaskStatusMeta>> = {
  draft: {
    label: "Draft",
    tone: "draft",
    description: "Captured work that is not authorized to run; trigger it manually to release it.",
    terminal: false,
  },
  held: {
    label: "Held",
    tone: "held",
    description: "Submitted, but prerequisite Tasks have not finished.",
    terminal: false,
  },
  queued: {
    label: "Queued",
    tone: "queued",
    description: "Authorized and waiting for a matching Worker to claim it.",
    terminal: false,
  },
  dispatched: {
    label: "Dispatched",
    tone: "dispatched",
    description: "A Worker has claimed this Task; processing may not have started yet.",
    terminal: false,
  },
  finished: {
    label: "Finished",
    tone: "finished",
    description: "The Worker reported that processing ended; this does not mean success or failure.",
    terminal: true,
  },
  cancelled: {
    label: "Cancelled",
    tone: "cancelled",
    description: "Explicitly cancelled; terminal.",
    terminal: true,
  },
};

/** Canonical status order for filters and summaries. */
export const TASK_STATUSES: readonly TaskStatus[] = [
  "draft",
  "held",
  "queued",
  "dispatched",
  "finished",
  "cancelled",
];

/* --------------------------------------------------------------------- */
/* Claim, cancel, executor, and activity labels                           */
/* --------------------------------------------------------------------- */

export const CANCEL_STATE_LABELS: Readonly<Record<CancelState, string>> = {
  confirmed: "Cancel confirmed",
  failed: "Cancel failed",
  uncertain: "Cancel uncertain",
  unsupported: "Cancel unsupported",
};

export const EXECUTOR_KIND_LABELS: Readonly<Record<ExecutorKind, string>> = {
  claude: "Claude",
  codex: "Codex",
  pi: "Pi",
  process: "Process",
};

/** The normalized final native turn outcome; never a Task success or quality verdict. */
export const RUN_END_OUTCOME_LABELS: Readonly<Record<RunEndOutcome, string>> = {
  completed: "Completed",
  failed: "Failed",
  interrupted: "Interrupted",
};

export const ACTIVITY_STATUS_LABELS: Readonly<Record<ActivityStatus, string>> = {
  running: "Running",
  completed: "Completed",
  incomplete: "Incomplete",
};

/**
 * `resolved/total` from the Hub's Progress summary. A `null` summary means the
 * Harness never reported, which is stated as `—`, never as zero.
 */
export function formatProgressCounts(summary: ProgressSummary | null | undefined): string {
  if (summary == null) {
    return "—";
  }
  return `${formatCount(summary.resolvedSteps)}/${formatCount(summary.totalSteps)}`;
}

/* --------------------------------------------------------------------- */
/* Value formatting                                                       */
/* --------------------------------------------------------------------- */

function pad2(value: number): string {
  return String(value).padStart(2, "0");
}

/** Compact relative age, e.g. `just now`, `42s ago`, `7m ago`, `in 2h`. */
export function formatRelativeTime(
  ms: number | null | undefined,
  nowMs: number = Date.now(),
): string {
  if (ms == null || !Number.isFinite(ms)) {
    return "—";
  }
  const delta = nowMs - ms;
  const magnitude = Math.abs(delta);
  if (magnitude < 5_000) {
    return "just now";
  }
  const wrap = (value: string): string => (delta < 0 ? `in ${value}` : `${value} ago`);
  if (magnitude < 60_000) {
    return wrap(`${Math.floor(magnitude / 1_000)}s`);
  }
  if (magnitude < 3_600_000) {
    return wrap(`${Math.floor(magnitude / 60_000)}m`);
  }
  if (magnitude < 86_400_000) {
    return wrap(`${Math.floor(magnitude / 3_600_000)}h`);
  }
  return wrap(`${Math.floor(magnitude / 86_400_000)}d`);
}

/** Local `YYYY-MM-DD HH:mm:ss` timestamp; `—` when unknown. */
export function formatTimestamp(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms)) {
    return "—";
  }
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) {
    return "—";
  }
  return (
    `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}` +
    ` ${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}`
  );
}

/**
 * Compact local timestamp for one-line context: `HH:mm` today, `MM-DD HH:mm`
 * this year, otherwise `YYYY-MM-DD HH:mm`.
 */
export function formatCompactDateTime(ms: number): string {
  const date = new Date(ms);
  const now = new Date();
  if (Number.isNaN(date.getTime())) {
    return "Unknown time";
  }
  const time = `${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
  if (
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate()
  ) {
    return time;
  }
  const day = `${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${time}`;
  return date.getFullYear() === now.getFullYear()
    ? day
    : `${date.getFullYear()}-${day}`;
}

/** Grouped integer for counts (`1,248`). */
export function formatCount(value: number): string {
  if (!Number.isFinite(value)) {
    return "—";
  }
  return new Intl.NumberFormat("en-US").format(value);
}

/**
 * Run duration from the Harness process's own `startedAtMs` / `endedAtMs`.
 * Both facts must exist; an unfinished run states `—`, never an estimate.
 */
export function formatDuration(
  startedAtMs: number | null | undefined,
  endedAtMs: number | null | undefined,
): string {
  if (
    startedAtMs == null ||
    endedAtMs == null ||
    !Number.isFinite(startedAtMs) ||
    !Number.isFinite(endedAtMs)
  ) {
    return "—";
  }
  const totalSeconds = Math.max(0, Math.round((endedAtMs - startedAtMs) / 1_000));
  if (totalSeconds < 60) {
    return `${totalSeconds}s`;
  }
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  if (minutes < 60) {
    return seconds === 0 ? `${minutes}m` : `${minutes}m ${seconds}s`;
  }
  const hours = Math.floor(minutes / 60);
  const remainder = minutes % 60;
  return remainder === 0 ? `${hours}h` : `${hours}h ${remainder}m`;
}

/**
 * A capability the Worker reports that is not in the Hub list. Such a name can
 * never match a Task requirement, so it stays visibly flagged.
 */
export function isUnknownCapability(
  name: string,
  unknownCapabilities: readonly string[] | undefined,
): boolean {
  return unknownCapabilities?.includes(name) ?? false;
}

/** Copy-ready Worker pairing command. */
export function buildPairCommand(hubUrl: string): string {
  return `read -rs -p 'Enrollment code: ' code; printf '\\n'; printf '%s\\n' "$code" | myrlet pair --hub-url '${hubUrl.trim()}'`;
}
