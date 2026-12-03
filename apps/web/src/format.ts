/**
 * Single source of truth for human-facing facts.
 *
 * Every view renders Task status, cancellation, time, and counts through these
 * helpers so wording and provenance stay truthful and identical everywhere.
 * Notably `finished` reads "已结束" — never "已完成", "成功", or a green
 * checkmark. The wire enum stays English; only the visible label is Chinese.
 * Pure Task Tree projection lives in `model/taskTree.ts`.
 */

import type {
  ActivityStatus,
  CancelState,
  ExecutorKind,
  ProgressSummary,
  TaskStatus,
} from "./api/types";

/* --------------------------------------------------------------------- */
/* Task status                                                            */
/* --------------------------------------------------------------------- */

export interface TaskStatusMeta {
  /** Concise visible label. `finished` is always "已结束". */
  readonly label: string;
  /** CSS tone suffix (`data-tone`), also the status token family name. */
  readonly tone: TaskStatus;
  /** Honest one-line meaning of the state. */
  readonly description: string;
  /** `finished` and `cancelled` never change again. */
  readonly terminal: boolean;
}

export const TASK_STATUS_META: Readonly<Record<TaskStatus, TaskStatusMeta>> = {
  held: {
    label: "等依赖",
    tone: "held",
    description: "已提交，但前置任务尚未结束。",
    terminal: false,
  },
  queued: {
    label: "待认领",
    tone: "queued",
    description: "已获授权，等待符合条件的 Worker 认领。",
    terminal: false,
  },
  dispatched: {
    label: "已认领",
    tone: "dispatched",
    description: "Worker 已认领此任务；处理可能尚未开始。",
    terminal: false,
  },
  finished: {
    label: "已结束",
    tone: "finished",
    description: "Worker 报告处理已结束，不代表成功或失败。",
    terminal: true,
  },
  cancelled: {
    label: "已取消",
    tone: "cancelled",
    description: "已明确取消，终态。",
    terminal: true,
  },
};

/** Canonical status order for filters and summaries. */
export const TASK_STATUSES: readonly TaskStatus[] = [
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
  claude: "Claude Code",
  codex: "Codex",
  pi: "Pi",
  process: "Process",
};

export const ACTIVITY_STATUS_LABELS: Readonly<Record<ActivityStatus, string>> = {
  running: "Running",
  completed: "Completed",
  unknown: "Unknown",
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

/**
 * The Harness's own remaining-time estimate, rendered exactly as reported
 * (`0s` included). `null` means unknown and stays `—`; nothing counts it down.
 */
export function formatEstimate(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms) || ms < 0) {
    return "—";
  }
  const totalSeconds = Math.floor(ms / 1_000);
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

function formatEstimateZh(ms: number): string {
  const totalSeconds = Math.floor(ms / 1_000);
  if (totalSeconds < 60) return `${totalSeconds} 秒`;
  const minutes = Math.floor(totalSeconds / 60);
  if (minutes < 60) return `${minutes} 分钟`;
  const hours = Math.floor(minutes / 60);
  return minutes % 60 === 0 ? `${hours} 小时` : `${hours} 小时 ${minutes % 60} 分钟`;
}

export function formatRelativeTimeZh(
  ms: number | null | undefined,
  nowMs: number = Date.now(),
): string {
  if (ms == null || !Number.isFinite(ms)) return "未知";
  const magnitude = Math.abs(nowMs - ms);
  const suffix = nowMs < ms ? "后" : "前";
  if (magnitude < 60_000) return `${Math.max(1, Math.floor(magnitude / 1_000))} 秒${suffix}`;
  if (magnitude < 3_600_000) return `${Math.floor(magnitude / 60_000)} 分钟${suffix}`;
  if (magnitude < 86_400_000) return `${Math.floor(magnitude / 3_600_000)} 小时${suffix}`;
  return `${Math.floor(magnitude / 86_400_000)} 天${suffix}`;
}

/** A stale Harness estimate keeps its reporting time instead of sounding live. */
export function formatStaleEstimate(
  estimateMs: number | null | undefined,
  updatedAtMs: number,
  workerOnline: boolean,
  nowMs: number = Date.now(),
): { readonly text: string; readonly stale: boolean } | null {
  if (estimateMs == null || !Number.isFinite(estimateMs) || estimateMs < 0) return null;
  const stale = !workerOnline || nowMs > updatedAtMs + estimateMs;
  return stale
    ? {
        text: `上次预计剩余 ${formatEstimateZh(estimateMs)} · ${formatRelativeTimeZh(updatedAtMs, nowMs)}`,
        stale: true,
      }
    : { text: `预计剩余 ${formatEstimateZh(estimateMs)}`, stale: false };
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
export function buildPairCommand(hubUrl: string, code: string): string {
  return `worker pair --hub-url '${hubUrl.trim()}' --code '${code.trim()}'`;
}
