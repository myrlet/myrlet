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
  CoordinationState,
  DependencyCondition,
  ExecutorKind,
  RoundEndReason,
  RoundStats,
  RunEndOutcome,
  TaskState,
  TaskStatus,
} from "./api/types";

/** Labels describe the edge, separately from the upstream Task's current state. */
export const DEPENDENCY_LABELS: Record<DependencyCondition, string> = {
  idle: "Idle round or finish",
  finished: "Finish",
};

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
  /** `finished`, `failed`, and `cancelled` never change again. */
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
  starting: {
    label: "Starting",
    tone: "starting",
    description: "A Worker claimed this Task and holds its Slot; execution has not begun yet.",
    terminal: false,
  },
  running: {
    label: "Running",
    tone: "running",
    description: "The Worker reports actual execution in the current Round.",
    terminal: false,
  },
  idle: {
    label: "Idle",
    tone: "idle",
    description: "The Round settled and the Worker holds the claim between Rounds; Idle does not mean the work is complete.",
    terminal: false,
  },
  closing: {
    label: "Closing",
    tone: "closing",
    description: "Close was requested; accepted work drains before the Worker reports Finish.",
    terminal: false,
  },
  finished: {
    label: "Finished",
    tone: "finished",
    description: "The Worker reported that processing ended; this does not mean success or failure.",
    terminal: true,
  },
  failed: {
    label: "Failed",
    tone: "failed",
    description: "Execution terminated abnormally; the deliverable is not trusted.",
    terminal: true,
  },
  cancelled: {
    label: "Cancelled",
    tone: "cancelled",
    description: "Explicitly cancelled; terminal.",
    terminal: true,
  },
};

/**
 * Coordination states, derived by the Hub from a group's children. Each label
 * names the group so a finished group never reads as a finished execution. The
 * tone reuses an execution token family; the label and description carry the meaning.
 */
export const COORDINATION_STATE_META: Readonly<Record<CoordinationState, TaskStatusMeta>> = {
  pending: {
    label: "Group pending",
    tone: "queued",
    description: "Coordination group: no child work is running and the group has not finished; an empty group stays pending. Derived by the Hub from its children.",
    terminal: false,
  },
  active: {
    label: "Group active",
    tone: "running",
    description: "Coordination group: child work is running. Derived by the Hub from its children; the group itself never runs.",
    terminal: false,
  },
  finished: {
    label: "Group finished",
    tone: "finished",
    description: "Coordination group: every child Task has ended. Derived by the Hub from its children; this is not a result and changes if a new child is added.",
    terminal: true,
  },
};

/** The wording for one served `kind` and `status` pair. */
export function taskStateMeta(state: TaskState): TaskStatusMeta {
  return state.kind === "coordination"
    ? COORDINATION_STATE_META[state.status]
    : TASK_STATUS_META[state.status];
}

/** Canonical execution status order for filters and summaries. */
export const TASK_STATUSES: readonly TaskStatus[] = [
  "draft",
  "held",
  "queued",
  "starting",
  "running",
  "idle",
  "closing",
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
  acp: "ACP",
  process: "Process",
};

/** The normalized final native turn outcome; never a Task success or quality verdict. */
export const RUN_END_OUTCOME_LABELS: Readonly<Record<RunEndOutcome, string>> = {
  completed: "Completed",
  failed: "Failed",
  interrupted: "Interrupted",
};

/** Why a Round ended; `idle` opens the next Round, the others settle it. */
export const ROUND_END_REASON_LABELS: Readonly<Record<RoundEndReason, string>> = {
  idle: "Idle",
  closed: "Closed",
  interrupted: "Interrupted",
  terminated: "Terminated",
  cancelled: "Cancelled",
  timeout: "Timeout",
};

export const ACTIVITY_STATUS_LABELS: Readonly<Record<ActivityStatus, string>> = {
  running: "Running",
  completed: "Completed",
  incomplete: "Incomplete",
};

/**
 * `completed/known` from the Hub's derived Round statistics. No reported steps
 * states `—`, never zero. Settled Rounds do not imply every step is done.
 */
export function formatRoundStepCounts(rounds: RoundStats | null | undefined): string {
  if (rounds == null || rounds.knownSteps <= 0) {
    return "—";
  }
  return `${formatCount(rounds.completedSteps)}/${formatCount(rounds.knownSteps)}`;
}

/** `completed/known` counts for one Round's own latest report. */
export function formatRoundCounts(knownSteps: number, completedSteps: number): string {
  return knownSteps <= 0 ? "—" : `${formatCount(completedSteps)}/${formatCount(knownSteps)}`;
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
export function formatCompactDateTime(ms: number, precision: "minute" | "second" = "minute"): string {
  const date = new Date(ms);
  const now = new Date();
  if (Number.isNaN(date.getTime())) {
    return "Unknown time";
  }
  const time = `${pad2(date.getHours())}:${pad2(date.getMinutes())}${precision === "second" ? `:${pad2(date.getSeconds())}` : ""}`;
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

/** Slot display label for a Task's raw Slot id (`slot-2` → `Slot 2`). */
export function slotLabel(slotId: string | null): string | null {
  if (slotId === null) return null;
  return `Slot ${slotId.replace(/^slot-/, "")}`;
}

/** Grouped integer for counts (`1,248`). */
export function formatCount(value: number): string {
  if (!Number.isFinite(value)) {
    return "—";
  }
  return new Intl.NumberFormat("en-US").format(value);
}

/**
 * Compact duration for one reported millisecond value (activity/tool/reasoning
 * and other single-value timings). Returns `null` for absent or invalid input.
 */
export function formatDurationMs(durationMs: number | null | undefined): string | null {
  if (durationMs == null || !Number.isFinite(durationMs) || durationMs < 0) return null;
  if (durationMs < 1000) return `${Math.round(durationMs)}ms`;
  const totalSeconds = durationMs / 1000;
  if (totalSeconds < 60) {
    return `${totalSeconds < 10 ? totalSeconds.toFixed(1) : Math.round(totalSeconds)}s`;
  }
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = Math.round(totalSeconds % 60);
  if (minutes < 60) {
    return seconds > 0 ? `${minutes}m ${seconds}s` : `${minutes}m`;
  }
  const hours = Math.floor(minutes / 60);
  const remainder = minutes % 60;
  return remainder === 0 ? `${hours}h` : `${hours}h ${remainder}m`;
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
